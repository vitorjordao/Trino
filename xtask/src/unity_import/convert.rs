//! A document of the export (a scene, a prefab, a model) as Trino entities.
//!
//! The walk is the object list's: parents before children. Each object
//! becomes an entity with the same name (made unique among its siblings),
//! the same local transform (the rotation converted to the engine's Euler
//! degrees), and the components the engine has a place for. A prefab
//! instance whose overrides fit what an instance can override stays an
//! instance; every other one is unpacked into plain entities, and the report
//! says why.

use std::collections::{HashMap, HashSet};

use trino_scene::{
    CharacterComponent, ColliderComponent, Entity, LodDef, ModelComponent, Override,
    PrefabInstance, PropField, PropValue, PropsComponent, ShadowCastDef, ShadowComponent, ShapeDef,
    Transform,
};
use trino_unity::json::Value;
use trino_unity::{Document, Export, Resolved};

use super::assets::{Assets, MaterialInfo, MeshHandle};
use super::math::{self, Mat, Turn};
use super::names::Siblings;
use super::report::Report;
use super::rules::{Rules, ScriptRule};

/// What is shared by every document of one import.
pub struct Shared<'a> {
    pub export: &'a Export,
    pub rules: &'a Rules,
    pub assets: Assets<'a>,
    pub report: Report,
    /// Unity layer names by index (`project.json`).
    pub layers: Vec<String>,
    /// Prefab files by the guid of their document.
    pub prefabs: HashMap<String, PrefabInfo>,
    /// Names the prefab files take: guid -> `prefabs/<name>`.
    pub prefab_names: HashMap<String, String>,
    /// The Trino layers (Unity layer indices used by a collider) in use.
    pub used_layers: std::collections::BTreeSet<usize>,
    /// Project classes with no rule (strict mode fails on them).
    pub unmapped: std::collections::BTreeSet<String>,
}

/// A prefab written from a document.
#[derive(Clone, Debug)]
pub struct PrefabInfo {
    /// `prefabs/<name>`.
    pub logical: String,
    /// The tree (its root has an identity transform).
    pub root: Entity,
    /// Object id in the document -> its name path below the prefab's parent
    /// (the root's own name first: `Tree/trunk/leaves`).
    pub paths: HashMap<String, String>,
    /// Name paths (root first) of entities that draw one material through
    /// one model: the ones an instance can give another material.
    pub single_material: HashSet<String>,
}

/// One object to compare against its entity once the scene is resolved.
#[derive(Clone, Debug)]
pub struct AuditItem {
    pub unity_path: String,
    /// The entity's name path in the written scene.
    pub expected: String,
    pub world: Mat,
    /// The prefab instance (its root object's id) whose file holds the
    /// entity, when the object is part of one.
    pub instance: Option<String>,
}

/// What a document became.
pub struct DocOut {
    pub roots: Vec<Entity>,
    pub audit: Vec<AuditItem>,
    /// Object id -> name path in the document.
    pub names: HashMap<String, String>,
    pub extras: Extras,
    /// The sun, the main camera and what the render settings say, for a
    /// scene.
    pub env: SceneFacts,
    /// Name paths of batching-static entities that draw a model.
    pub statics: HashSet<String>,
    /// Prefab instances kept as instances / unpacked into entities.
    pub kept: usize,
    pub unpacked: usize,
}

/// Facts the scene's environment is made from.
#[derive(Default, Clone, Debug)]
pub struct SceneFacts {
    pub sun: Option<(Mat, [f64; 4])>,
    pub camera: Option<(Mat, f64, bool)>,
    pub camera_clear: Option<[f64; 4]>,
}

/// What has no place in the scene file yet: side files.
#[derive(Default, Clone, Debug)]
pub struct Extras {
    /// `(entity, kind, text)`.
    pub lights: Vec<String>,
    pub physics: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Scene,
    Prefab,
}

struct Build<'s, 'a> {
    sh: &'s mut Shared<'a>,
    doc: &'a Document,
    mode: Mode,
    scope: String,
    kids: HashMap<Option<String>, Vec<usize>>,
    forced: &'s HashSet<String>,
    names: HashMap<String, String>,
    audit: Vec<AuditItem>,
    extras: Extras,
    /// The root's world matrix inverse, for a prefab (its objects are
    /// placed relative to the root).
    base: Mat,
    /// Object id -> `(group object id, level)` for renderers in a LOD group.
    lod_member: HashMap<String, (String, usize)>,
    /// `(group object id, level, model path)` waiting for level 0's entity.
    lod_models: Vec<(String, usize, String)>,
    props_todo: Vec<PropsTodo>,
    single_material: HashSet<String>,
    facts: SceneFacts,
    /// Object ids of the instance members covered by an instance entity.
    covered: HashSet<String>,
    root_name: String,
    statics: HashSet<String>,
    kept: usize,
    unpacked: usize,
}

/// The blocks of `e` that have the field `key`: (position, which of its
/// kind, block).
fn with_key<'a>(e: &'a Entity, key: &str) -> Vec<(usize, &'a PropsComponent)> {
    trino_scene::props::numbered(e.blocks())
        .filter(|(_, p)| p.get(key).is_some())
        .collect()
}

struct PropsTodo {
    path: String,
    object: usize,
    comp: usize,
    kind: String,
    keep: Option<Vec<String>>,
}

fn nums(v: &Value) -> Vec<f64> {
    v.floats().unwrap_or_default()
}

fn vec3(v: &Value) -> [f64; 3] {
    let f = nums(v);
    [
        f.first().copied().unwrap_or(0.0),
        f.get(1).copied().unwrap_or(0.0),
        f.get(2).copied().unwrap_or(0.0),
    ]
}

fn f32_of(v: &Value, default: f32) -> f32 {
    v.as_f64().map_or(default, |x| x as f32)
}

fn world_of(o: &Value) -> Mat {
    math::from_flat(&nums(o.at("world"))).unwrap_or(math::IDENTITY)
}

fn to_mat(m: &trino_core::Mat34) -> Mat {
    let mut out = math::IDENTITY;
    for r in 0..3 {
        for c in 0..4 {
            out[r][c] = m.m[r][c] as f64;
        }
    }
    out
}

fn color_bytes(c: &[f64], scale: f64) -> [u8; 3] {
    let b = |i: usize| (c.get(i).copied().unwrap_or(0.0) * scale).clamp(0.0, 1.0);
    [
        (b(0) * 255.0).round() as u8,
        (b(1) * 255.0).round() as u8,
        (b(2) * 255.0).round() as u8,
    ]
}

/// Converts one document. `forced` are instance roots to unpack.
pub fn convert_doc<'s, 'a>(
    sh: &'s mut Shared<'a>,
    doc: &'a Document,
    mode: Mode,
    forced: &'s HashSet<String>,
) -> DocOut {
    let objects = doc.objects();
    let mut kids: HashMap<Option<String>, Vec<usize>> = HashMap::new();
    for (i, o) in objects.iter().enumerate() {
        kids.entry(o.str("parent").map(str::to_string))
            .or_default()
            .push(i);
    }
    let scope = format!(
        "{} {}",
        doc.kind.trim_end_matches('s'),
        file_stem(&doc.path)
    );
    let base = if mode == Mode::Prefab {
        // The prefab's root: its world matrix is undone, so the parts keep
        // their places relative to it.
        objects
            .first()
            .and_then(|r| math::inverse(&world_of(r)))
            .unwrap_or(math::IDENTITY)
    } else {
        math::IDENTITY
    };
    let mut b = Build {
        sh,
        doc,
        mode,
        scope,
        kids,
        forced,
        names: HashMap::new(),
        audit: Vec::new(),
        extras: Extras::default(),
        base,
        lod_member: HashMap::new(),
        lod_models: Vec::new(),
        props_todo: Vec::new(),
        single_material: HashSet::new(),
        facts: SceneFacts::default(),
        covered: HashSet::new(),
        root_name: String::new(),
        statics: HashSet::new(),
        kept: 0,
        unpacked: 0,
    };
    b.scan_lod_groups();
    let roots_idx = b.kids.get(&None).cloned().unwrap_or_default();
    let mut siblings = Siblings::default();
    let mut roots = Vec::new();
    for i in roots_idx {
        if mode == Mode::Prefab && !roots.is_empty() {
            break; // a prefab has one root
        }
        if let Some(e) = b.object(i, "", &math::IDENTITY, &mut siblings) {
            roots.push(e);
        }
    }
    b.finish(&mut roots);
    DocOut {
        roots,
        audit: b.audit,
        names: b.names,
        extras: b.extras,
        env: b.facts,
        statics: b.statics,
        kept: b.kept,
        unpacked: b.unpacked,
    }
}

pub fn file_stem(path: &str) -> String {
    let f = path.rsplit('/').next().unwrap_or(path);
    f.rsplit_once('.').map_or(f, |(s, _)| s).to_string()
}

impl<'s, 'a> Build<'s, 'a> {
    fn export(&self) -> &'a Export {
        self.sh.export
    }

    fn obj(&self, i: usize) -> &'a Value {
        &self.doc.objects()[i]
    }

    fn children_of(&self, id: &str) -> Vec<usize> {
        self.kids
            .get(&Some(id.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    /// Which renderers belong to which level of which LOD group.
    fn scan_lod_groups(&mut self) {
        for o in self.doc.objects() {
            let Some(gid) = o.str("id") else { continue };
            for c in o.arr("components") {
                if c.str("kind") != Some("lod_group") {
                    continue;
                }
                for (level, lod) in c.at("props").arr("lods").iter().enumerate() {
                    for r in lod.arr("renderers") {
                        if let Some(oid) = r.str("object") {
                            self.lod_member
                                .insert(oid.to_string(), (gid.to_string(), level));
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Objects
    // ------------------------------------------------------------------

    /// The entity of object `i` under a parent whose engine world matrix is
    /// `parent_eng`.
    fn object(
        &mut self,
        i: usize,
        parent_path: &str,
        parent_eng: &Mat,
        siblings: &mut Siblings,
    ) -> Option<Entity> {
        let o = self.obj(i);
        let id = o.str("id").unwrap_or("").to_string();
        let unity_name = o.str("name").unwrap_or("").to_string();
        let name = siblings.take(&unity_name);
        if name != unity_name {
            self.sh.report.info(
                "renamed",
                &self.scope,
                format!(
                    "`{unity_name}` is `{name}` (names are unique among siblings and have no `/`)"
                ),
            );
        }
        let path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        self.names.insert(id.clone(), path.clone());
        let is_prefab_root = self.mode == Mode::Prefab && self.root_name.is_empty();
        if is_prefab_root {
            self.root_name = name.clone();
        }

        let plan = if self.mode == Mode::Scene {
            self.plan_instance(o)
        } else {
            Plan::Plain
        };
        let mut e = Entity::new(name);
        let desired = math::mul(&self.base, &world_of(o));
        let eng = self.place(&mut e, o, parent_eng, &desired, is_prefab_root, &path);
        e.visible = o.at("active").as_bool().unwrap_or(true);
        if let Some(t) = self.sh.rules.tag(o.str("tag").unwrap_or("")) {
            e.tags.push(t);
        }

        match plan {
            Plan::Fit(fit) => {
                self.kept += 1;
                let mut inst = PrefabInstance::new(fit.logical.clone());
                inst.overrides = fit.overrides;
                e.prefab = Some(inst);
                // Every member is covered by the prefab's file.
                for m in self.doc.objects() {
                    if m.at("prefab").str("root") == Some(&id) {
                        let mid = m.str("id").unwrap_or("").to_string();
                        self.covered.insert(mid.clone());
                        if let Some(src) = m.at("prefab").str("source")
                            && let Some(rel) = fit.paths.get(src)
                        {
                            let full = format!("{path}/{rel}");
                            self.names.insert(mid.clone(), full.clone());
                            self.audit.push(AuditItem {
                                unity_path: m.str("path").unwrap_or("").to_string(),
                                expected: full,
                                world: world_of(m),
                                instance: Some(id.clone()),
                            });
                        } else if m.str("id") != Some(&id) {
                            self.sh.report.warn(
                                "instance_part",
                                &self.scope,
                                format!(
                                    "`{}` has no counterpart in prefab `{}`: not audited",
                                    m.str("path").unwrap_or(""),
                                    fit.logical
                                ),
                            );
                        }
                    }
                }
                self.audit.push(AuditItem {
                    unity_path: o.str("path").unwrap_or("").to_string(),
                    expected: path.clone(),
                    world: world_of(o),
                    instance: Some(id.clone()),
                });
                // Added objects under the root stay children of the instance.
                let mut kids = Siblings::default();
                kids.take(&fit.root_name);
                for ci in self.children_of(&id) {
                    let c = self.obj(ci);
                    if c.at("prefab").str("root") == Some(&id) {
                        continue;
                    }
                    if let Some(child) = self.object(ci, &path, &eng, &mut kids) {
                        e.children.push(child);
                    }
                }
            }
            Plan::Plain | Plan::Unpack(_) => {
                if let Plan::Unpack(why) = &plan {
                    self.sh.report.warn(
                        "unpacked",
                        &self.scope,
                        format!("`{path}` is unpacked into plain entities: {why}"),
                    );
                    self.unpacked += 1;
                }
                if self.mode == Mode::Scene {
                    self.audit.push(AuditItem {
                        unity_path: o.str("path").unwrap_or("").to_string(),
                        expected: path.clone(),
                        world: world_of(o),
                        instance: None,
                    });
                }
                self.components(i, &mut e, &path, &id, &world_of(o));
                if e.model.is_some() && o.at("static_flags").as_u64().unwrap_or(0) & 4 != 0 {
                    self.statics.insert(path.clone());
                }
                let mut kids = Siblings::default();
                for ci in self.children_of(&id) {
                    if let Some(child) = self.object(ci, &path, &eng, &mut kids) {
                        e.children.push(child);
                    }
                }
                if !e.visible {
                    e.collider = None;
                }
            }
        }
        // A prefab keeps a flat record of what its entities are.
        Some(e)
    }

    /// The local transform of `e`, the audit's engine matrix and the world
    /// matrix the children are placed under.
    fn place(
        &mut self,
        e: &mut Entity,
        o: &Value,
        parent_eng: &Mat,
        desired_world: &Mat,
        identity: bool,
        path: &str,
    ) -> Mat {
        let local = o.at("local");
        let t = vec3(local.at("t"));
        let s = vec3(local.at("s"));
        let q = nums(local.at("r"));
        let (rot, gimbal) = if q.len() == 4 {
            math::euler_degrees(&math::quat_matrix([q[0], q[1], q[2], q[3]]))
        } else {
            ([0.0; 3], false)
        };
        if identity {
            e.transform = Transform::default();
            return math::mul(parent_eng, &to_mat(&e.transform.matrix()));
        }
        if gimbal {
            self.sh.report.info(
                "gimbal",
                &self.scope,
                format!(
                    "`{path}` looks straight up or down (Y at 90 degrees): X and Z are one angle there, \
                     so Z is 0 and X carries the turn"
                ),
            );
        }
        if s.iter().any(|v| *v < 0.0) {
            self.sh.report.warn(
                "negative_scale",
                &self.scope,
                format!("`{path}` has a negative scale {s:?}: it mirrors its model"),
            );
        } else if (s[0] - s[1]).abs() > 1e-5 || (s[1] - s[2]).abs() > 1e-5 {
            self.sh
                .report
                .info("non_uniform_scale", &self.scope, format!("`{path}` {s:?}"));
        }
        e.transform = Transform {
            pos: [t[0] as f32, t[1] as f32, t[2] as f32],
            rot: [
                rot[0] as f32 + 0.0,
                rot[1] as f32 + 0.0,
                rot[2] as f32 + 0.0,
            ],
            quat: None,
            scale: [s[0] as f32, s[1] as f32, s[2] as f32],
        };
        let mut eng = math::mul(parent_eng, &to_mat(&e.transform.matrix()));
        let want = [
            desired_world[0][3],
            desired_world[1][3],
            desired_world[2][3],
        ];
        let got = [eng[0][3], eng[1][3], eng[2][3]];
        if math::dist(want, got) > 2e-4
            && let Some(inv) = math::inverse(parent_eng)
        {
            // The engine's rotation is approximate: place the entity where the
            // engine's own parent matrix puts it on the right world spot.
            let fixed = math::point(&inv, want);
            let moved = math::dist(fixed, [t[0], t[1], t[2]]) * 1000.0;
            e.transform.pos = [fixed[0] as f32, fixed[1] as f32, fixed[2] as f32];
            eng = math::mul(parent_eng, &to_mat(&e.transform.matrix()));
            self.sh.report.info(
                "compensated",
                &self.scope,
                format!(
                    "`{path}`: local position moved {moved:.1} mm so the engine's approximate \
                     rotation of its parents lands it on the right spot"
                ),
            );
        }
        eng
    }

    // ------------------------------------------------------------------
    // Prefab instances
    // ------------------------------------------------------------------

    fn plan_instance(&mut self, o: &'a Value) -> Plan {
        let inst = o.at("instance");
        if inst.as_obj().is_none() {
            return Plan::Plain;
        }
        let id = o.str("id").unwrap_or("");
        let kind = inst.str("asset_kind").unwrap_or("");
        if kind == "missing" {
            return Plan::Unpack("its prefab is missing from the project".into());
        }
        if self.forced.contains(id) {
            return Plan::Unpack(
                "kept as an instance, a part landed more than 1 mm from Unity's (the engine's \
                 rotation is approximate)"
                    .into(),
            );
        }
        let export = self.export();
        let Some(Resolved::Object { doc: adoc, .. }) = export.resolve(self.doc, inst.at("asset"))
        else {
            return Plan::Unpack("its prefab asset is not in the export".into());
        };
        let Some(info) = self.sh.ensure_prefab(adoc) else {
            return Plan::Unpack("its prefab could not be written".into());
        };
        let info = info.clone();
        let root_name = info.root.name.clone();
        let mut overrides: Vec<Override> = Vec::new();
        let add = |ovr: &mut Vec<Override>, target: &str| -> usize {
            if let Some(p) = ovr.iter().position(|x| x.target == target) {
                p
            } else {
                ovr.push(Override {
                    target: target.to_string(),
                    ..Override::default()
                });
                ovr.len() - 1
            }
        };
        for m in inst.arr("modifications") {
            let prop = m.str("property").unwrap_or("");
            let tp = m.str("target_path").unwrap_or("");
            if tp.is_empty()
                && (prop == "m_Name"
                    || prop == "m_IsActive"
                    || prop == "m_RootOrder"
                    || prop == "m_ConstrainProportionsScale"
                    || prop.starts_with("m_LocalPosition.")
                    || prop.starts_with("m_LocalRotation.")
                    || prop.starts_with("m_LocalEulerAnglesHint.")
                    || prop.starts_with("m_LocalScale."))
            {
                continue;
            }
            // A component the importer leaves out (the animator: clips and
            // controllers come with the rig import): its overrides go with it.
            if let Some(Resolved::Component { component, .. }) =
                m.get("target").and_then(|t| export.resolve(self.doc, t))
                && component.str("kind") == Some("animator")
            {
                self.sh.report.info(
                    "dropped_override",
                    &self.scope,
                    format!(
                        "`{}`: override of `{prop}` on an animator dropped (animators are not imported yet)",
                        o.str("path").unwrap_or("")
                    ),
                );
                continue;
            }
            // The entity of the prefab this modification is about.
            let below = m
                .get("target")
                .and_then(|t| export.resolve(self.doc, t))
                .and_then(|r| match r {
                    Resolved::Object { object, .. } => object.str("id").map(str::to_string),
                    Resolved::Component { object, .. } => object.str("id").map(str::to_string),
                    _ => None,
                })
                .and_then(|oid| info.paths.get(&oid).cloned())
                .and_then(|p| p.split_once('/').map(|(_, rest)| rest.to_string()))
                .or_else(|| tp.is_empty().then(String::new));
            let Some(below) = below else {
                return Plan::Unpack(format!(
                    "it overrides `{prop}` of `{tp}`, which has no part in the prefab"
                ));
            };
            if prop.starts_with("m_Materials.Array.data[") {
                let full = if below.is_empty() {
                    root_name.clone()
                } else {
                    format!("{root_name}/{below}")
                };
                if !info.single_material.contains(&full) {
                    return Plan::Unpack(format!(
                        "it gives `{}` another material, and that part draws several",
                        if tp.is_empty() { "the root" } else { tp }
                    ));
                }
                let Some(mi) = export
                    .resolve(self.doc, m.at("object"))
                    .and_then(|_| self.sh.material_of(self.doc, m.at("object"), &self.scope))
                else {
                    return Plan::Unpack("its material override has no material".into());
                };
                let k = add(&mut overrides, &below);
                overrides[k].material = Some(mi.logical);
                continue;
            }
            if prop == "m_IsActive" {
                let k = add(&mut overrides, &below);
                overrides[k].visible = Some(m.str("value") == Some("1"));
                continue;
            }
            // A field of a script whose props the prefab already has.
            if !prop.contains('.')
                && !prop.starts_with("m_")
                && let Some(target) = trino_scene::prefab::find_by_name_path_ref(&info.root, &below)
                && let [(nth, props)] = with_key(target, prop)[..]
                && let Some(old) = props.get(prop)
                && let Some(value) = parse_scalar(old, m.str("value").unwrap_or(""))
            {
                let k = add(&mut overrides, &below);
                let field = PropField::new(prop, value);
                let blocks = &mut overrides[k].blocks;
                // (`props` names no block: only for a part with one.)
                if target.blocks().count() == 1 {
                    overrides[k].props.push(field);
                } else if let Some(b) = blocks
                    .iter_mut()
                    .find(|b| b.kind == props.kind && b.nth == nth)
                {
                    b.fields.push(field);
                } else {
                    blocks.push(trino_scene::BlockOverride {
                        kind: props.kind.clone(),
                        nth,
                        enabled: None,
                        fields: vec![field],
                    });
                }
                continue;
            }
            return Plan::Unpack(format!(
                "it overrides `{prop}` of `{}`, which the importer does not turn into an override",
                if tp.is_empty() { "the root" } else { tp }
            ));
        }
        if let Some(r) = inst
            .arr("removed_objects")
            .iter()
            .chain(inst.arr("removed_components"))
            .next()
        {
            return Plan::Unpack(format!(
                "it removes `{}` from the prefab",
                r.str("target_path").unwrap_or("a part")
            ));
        }
        if !inst.arr("added_components").is_empty() {
            return Plan::Unpack("it adds components to the prefab's parts".into());
        }
        for a in inst.arr("added_objects") {
            let Some(aid) = a.as_str() else { continue };
            let parent = self.doc.object(aid).and_then(|x| x.str("parent"));
            if parent != Some(id) {
                return Plan::Unpack("it adds objects below the prefab's root".into());
            }
        }
        if !inst.arr("orphan_modifications").is_empty() {
            self.sh.report.info(
                "orphan_override",
                &self.scope,
                format!(
                    "`{}` carries {} override(s) of parts its prefab no longer has: dropped",
                    o.str("path").unwrap_or(""),
                    inst.arr("orphan_modifications").len()
                ),
            );
        }
        overrides.sort_by(|a, b| a.target.cmp(&b.target));
        Plan::Fit(Fit {
            logical: info.logical.clone(),
            overrides,
            paths: info.paths.clone(),
            root_name,
        })
    }

    // ------------------------------------------------------------------
    // Components
    // ------------------------------------------------------------------

    fn components(&mut self, i: usize, e: &mut Entity, path: &str, id: &str, world: &Mat) {
        let o = self.obj(i);
        let comps = o.arr("components");
        let kind_of = |c: &Value| c.str("kind").unwrap_or("").to_string();
        let filter = comps.iter().find(|c| kind_of(c) == "mesh_filter");
        let renderer = comps.iter().find(|c| kind_of(c) == "mesh_renderer");
        if let (Some(f), Some(r)) = (filter, renderer)
            && r.at("enabled").as_bool().unwrap_or(true)
        {
            self.renderer(e, path, id, f, r);
        }
        let mut colliders = 0usize;
        for (ci, c) in comps.iter().enumerate() {
            let kind = kind_of(c);
            match kind.as_str() {
                "mesh_filter" | "mesh_renderer" => {}
                "box_collider" | "sphere_collider" | "capsule_collider" | "mesh_collider" => {
                    if !c.at("enabled").as_bool().unwrap_or(true) {
                        continue;
                    }
                    let Some(col) = self.collider(o, c, &kind, world, path) else {
                        continue;
                    };
                    if e.collider.is_none() {
                        e.collider = Some(col);
                    } else {
                        colliders += 1;
                        let mut extra = Entity::new(format!("collider-{}", colliders + 1));
                        extra.collider = Some(col);
                        e.children.push(extra);
                    }
                }
                "character_controller" => {
                    let p = c.at("props");
                    e.character = Some(CharacterComponent {
                        height: f32_of(p.at("height"), 1.8),
                        radius: f32_of(p.at("radius"), 0.5),
                        max_slope_deg: f32_of(p.at("slope_limit"), 45.0),
                        step_height: f32_of(p.at("step_offset"), 0.0),
                    });
                }
                "rigidbody" => {
                    let p = c.at("props");
                    self.extras.physics.push(format!(
                        "(entity: {:?}, what: \"rigidbody\", mass: {}, kinematic: {}, gravity: {}, constraints: {})",
                        path,
                        p.at("mass").as_f64().unwrap_or(1.0),
                        p.at("is_kinematic").as_bool().unwrap_or(false),
                        p.at("use_gravity").as_bool().unwrap_or(true),
                        p.at("constraints").as_u64().unwrap_or(0),
                    ));
                    self.sh.report.info(
                        "rigidbody",
                        &self.scope,
                        format!("`{path}` has a rigidbody: the game's own code moves it (listed in the scene's physics-extra.ron)"),
                    );
                }
                "light" => self.light(path, world, c),
                "camera" => self.camera(o, world, c),
                "lod_group" => {}
                "script" => self.script(e, path, i, ci, c),
                "missing_script" => self.sh.report.warn(
                    "missing_script",
                    &self.scope,
                    format!("`{path}` has a component whose script is missing in Unity"),
                ),
                "skinned_mesh_renderer" => self.sh.report.warn(
                    "skinned_mesh",
                    &self.scope,
                    format!("`{path}` is a skinned mesh: skeletons and clips come with the rig import, not in this version; the entity has no model"),
                ),
                other => self.sh.report.info(
                    "component_not_imported",
                    &self.scope,
                    format!(
                        "`{path}`: {} ({other}) has no place in the scene yet",
                        c.str("type").unwrap_or("")
                    ),
                ),
            }
        }
    }

    fn renderer(&mut self, e: &mut Entity, path: &str, id: &str, filter: &'a Value, r: &'a Value) {
        let Some(mesh) = self.sh.assets.mesh(self.doc, filter.at("props").at("mesh")) else {
            self.sh.report.warn(
                "no_mesh",
                &self.scope,
                format!("`{path}` has a mesh renderer with no readable mesh"),
            );
            return;
        };
        let p = r.at("props");
        let mats: Vec<Option<MaterialInfo>> = p
            .arr("materials")
            .iter()
            .map(|m| self.sh.material_of(self.doc, m, &self.scope))
            .collect();
        let subs = mesh.submeshes.len().max(1);
        let pick = |k: usize| mats.get(k).or(mats.last()).cloned().flatten();
        let mut made: Vec<(Option<usize>, String, Option<MaterialInfo>)> = Vec::new();
        if subs == 1 || mats.len() <= 1 {
            // One draw: the whole mesh with the first material.
            let m = pick(0);
            if let Some(model) = self.sh.assets.visual_model(
                &mut self.sh.report,
                &self.scope,
                &mesh,
                None,
                m.as_ref(),
            ) {
                made.push((None, model, m));
            }
        } else {
            for k in 0..subs {
                let m = pick(k);
                if let Some(model) = self.sh.assets.visual_model(
                    &mut self.sh.report,
                    &self.scope,
                    &mesh,
                    Some(k),
                    m.as_ref(),
                ) {
                    made.push((Some(k), model, m));
                }
            }
            self.sh.report.info(
                "split_by_submesh",
                &self.scope,
                format!(
                    "`{path}` draws {subs} materials: one child entity and one model per submesh"
                ),
            );
        }
        // A LOD group's later levels are models of level 0's entity.
        if let Some((group, level)) = self.lod_member.get(id).cloned()
            && level > 0
        {
            if let Some((_, model, _)) = made.first() {
                self.lod_models.push((group, level, model.clone()));
            }
            return;
        }
        let single = made.len() == 1 && made[0].0.is_none();
        for (k, model, mat) in made {
            let mut mc = ModelComponent::new(model);
            mc.material = mat.map(|m| m.logical);
            if single {
                e.model = Some(mc);
                self.single_material.insert(path.to_string());
            } else {
                let mut child = Entity::new(format!("sub-{}", k.unwrap_or(0)));
                child.model = Some(mc);
                e.children.push(child);
            }
        }
        if p.str("cast_shadows") == Some("off") {
            e.shadow = Some(ShadowComponent {
                cast: ShadowCastDef::None,
                ..ShadowComponent::default()
            });
        }
    }

    fn collider(
        &mut self,
        o: &'a Value,
        c: &'a Value,
        kind: &str,
        world: &Mat,
        path: &str,
    ) -> Option<ColliderComponent> {
        let p = c.at("props");
        let trigger = p.at("is_trigger").as_bool().unwrap_or(false);
        let layer = o.at("layer").as_u64().unwrap_or(0) as usize;
        let layer_name = self.sh.layers.get(layer).cloned().unwrap_or_default();
        let layer = self.sh.rules.layer(&layer_name);
        if layer.is_some() {
            self.sh
                .used_layers
                .insert(o.at("layer").as_u64().unwrap_or(0) as usize);
        }
        let center = vec3(p.at("center"));
        let center32 = [center[0] as f32, center[1] as f32, center[2] as f32];
        let mut col = ColliderComponent {
            trigger,
            layer,
            offset: center32,
            ..ColliderComponent::default()
        };
        match kind {
            "box_collider" => {
                let s = vec3(p.at("size"));
                let size = [s[0] as f32, s[1] as f32, s[2] as f32];
                match math::box_turn(world) {
                    Turn::Aligned | Turn::Yawed => col.shape = ShapeDef::Box { size },
                    Turn::Tilted if !trigger => {
                        // The engine holds a box turned about Y only: a tilted
                        // one is its twelve triangles, exact.
                        let model = self.sh.assets.box_collision_model(center32, size);
                        col.shape = ShapeDef::Mesh(model);
                        col.offset = [0.0; 3];
                        self.sh.report.info(
                            "tilted_box",
                            &self.scope,
                            format!("`{path}`: a box tilted off the vertical is a 12-triangle mesh collider"),
                        );
                    }
                    Turn::Tilted => {
                        col.shape = ShapeDef::Box { size };
                        self.sh.report.warn(
                            "tilted_trigger",
                            &self.scope,
                            format!(
                                "`{path}`: a trigger tilted off the vertical is its bounding box"
                            ),
                        );
                    }
                }
            }
            "sphere_collider" => {
                col.shape = ShapeDef::Sphere {
                    radius: f32_of(p.at("radius"), 0.5),
                };
            }
            "capsule_collider" => {
                if p.at("direction").as_u64() == Some(1) {
                    col.shape = ShapeDef::Capsule {
                        radius: f32_of(p.at("radius"), 0.5),
                        height: f32_of(p.at("height"), 2.0),
                    };
                } else {
                    self.extras.physics.push(format!(
                        "(entity: {:?}, what: \"capsule along {}\", radius: {}, height: {})",
                        path,
                        if p.at("direction").as_u64() == Some(0) {
                            "X"
                        } else {
                            "Z"
                        },
                        p.at("radius").as_f64().unwrap_or(0.5),
                        p.at("height").as_f64().unwrap_or(2.0),
                    ));
                    self.sh.report.warn(
                        "capsule_axis",
                        &self.scope,
                        format!("`{path}`: a capsule along X or Z has no collider (the engine's capsules stand up); it is listed in physics-extra.ron"),
                    );
                    return None;
                }
            }
            "mesh_collider" => {
                let mesh = self.sh.assets.mesh(self.doc, p.at("mesh"))?;
                let convex = p.at("convex").as_bool().unwrap_or(false);
                if trigger {
                    // A mesh cannot be a zone: its bounds are.
                    let (c0, ext) = self.mesh_bounds(p.at("mesh"));
                    col.shape = ShapeDef::Box {
                        size: [ext[0] * 2.0, ext[1] * 2.0, ext[2] * 2.0],
                    };
                    col.offset = c0;
                    self.sh.report.warn(
                        "mesh_trigger",
                        &self.scope,
                        format!("`{path}`: a mesh trigger is its bounding box"),
                    );
                } else {
                    let model = self.sh.assets.collision_model(
                        &mut self.sh.report,
                        &self.scope,
                        &mesh,
                        convex,
                    )?;
                    col.shape = ShapeDef::Mesh(model);
                    col.offset = [0.0; 3];
                }
            }
            _ => return None,
        }
        Some(col)
    }

    fn mesh_bounds(&self, reference: &Value) -> ([f32; 3], [f32; 3]) {
        if let Some(Resolved::Entry { entry, .. }) = self.export().resolve(self.doc, reference) {
            let b = entry.at("bounds");
            let c = vec3(b.at("center"));
            let x = vec3(b.at("extents"));
            return (
                [c[0] as f32, c[1] as f32, c[2] as f32],
                [x[0] as f32, x[1] as f32, x[2] as f32],
            );
        }
        ([0.0; 3], [0.5; 3])
    }

    fn light(&mut self, path: &str, world: &Mat, c: &Value) {
        let p = c.at("props");
        let color = nums(p.at("color"));
        let intensity = p.at("intensity").as_f64().unwrap_or(1.0);
        match p.str("type") {
            Some("directional") => {
                if self.mode == Mode::Scene && self.facts.sun.is_none() {
                    self.facts.sun = Some((
                        *world,
                        [
                            color.first().copied().unwrap_or(1.0),
                            color.get(1).copied().unwrap_or(1.0),
                            color.get(2).copied().unwrap_or(1.0),
                            intensity,
                        ],
                    ));
                }
            }
            Some(kind @ ("point" | "spot")) => {
                self.extras.lights.push(format!(
                    "(entity: {:?}, kind: \"{kind}\", color: ({}, {}, {}), intensity: {}, range: {}, spot_angle: {})",
                    path,
                    color.first().copied().unwrap_or(1.0),
                    color.get(1).copied().unwrap_or(1.0),
                    color.get(2).copied().unwrap_or(1.0),
                    intensity,
                    p.at("range").as_f64().unwrap_or(10.0),
                    p.at("spot_angle").as_f64().unwrap_or(0.0),
                ));
                self.sh.report.info(
                    "light",
                    &self.scope,
                    format!("`{path}` is a {kind} light: the engine has no such light yet (listed in the scene's lights.ron)"),
                );
            }
            Some(other) => self.sh.report.info(
                "light",
                &self.scope,
                format!("`{path}`: {other} lights have no equivalent"),
            ),
            None => {}
        }
    }

    fn camera(&mut self, o: &Value, world: &Mat, c: &Value) {
        if self.mode != Mode::Scene {
            return;
        }
        let p = c.at("props");
        let main = o.str("tag") == Some("MainCamera");
        if self.facts.camera.is_none() || main {
            self.facts.camera = Some((
                *world,
                p.at("field_of_view").as_f64().unwrap_or(60.0),
                p.at("orthographic").as_bool().unwrap_or(false),
            ));
            self.facts.camera_clear = (p.str("clear_flags") == Some("solid_color")).then(|| {
                let b = nums(p.at("background"));
                [
                    b.first().copied().unwrap_or(0.0),
                    b.get(1).copied().unwrap_or(0.0),
                    b.get(2).copied().unwrap_or(0.0),
                    1.0,
                ]
            });
        }
    }

    // ------------------------------------------------------------------
    // Scripts and props
    // ------------------------------------------------------------------

    fn script(&mut self, e: &mut Entity, path: &str, oi: usize, ci: usize, c: &Value) {
        let class = c
            .at("script")
            .str("class")
            .or_else(|| c.str("type"))
            .unwrap_or("")
            .to_string();
        match self.sh.rules.script(&class).cloned() {
            None if Rules::is_package_class(&class) => {
                self.sh.report.info(
                    "package_script",
                    &self.scope,
                    format!("`{path}`: {class} (Unity's own) has no meaning here"),
                );
            }
            None => {
                self.sh.unmapped.insert(class.clone());
                self.sh.report.warn(
                    "unmapped_script",
                    &self.scope,
                    format!("`{path}`: class {class} has no rule (add one to the rules file)"),
                );
            }
            Some(ScriptRule::Ignore) => {}
            Some(ScriptRule::Tag(t)) => {
                if !e.tags.contains(&t) {
                    e.tags.push(t);
                }
            }
            Some(ScriptRule::Collider { trigger }) => {
                if e.collider.is_none() {
                    e.collider = Some(ColliderComponent {
                        shape: ShapeDef::Auto,
                        trigger,
                        ..ColliderComponent::default()
                    });
                }
            }
            Some(ScriptRule::Props { kind, fields }) => {
                self.props_todo.push(PropsTodo {
                    path: path.to_string(),
                    object: oi,
                    comp: ci,
                    kind,
                    keep: fields,
                });
            }
        }
    }

    /// The deferred work: props (they name other entities), LOD levels.
    fn finish(&mut self, roots: &mut Vec<Entity>) {
        let mut wrapper = Entity::new("");
        wrapper.children = std::mem::take(roots);
        let todo = std::mem::take(&mut self.props_todo);
        for t in todo {
            let comp = &self.obj(t.object).arr("components")[t.comp];
            let props = self.props_of(&t, comp);
            if let Some(target) = trino_scene::prefab::find_by_name_path(&mut wrapper, &t.path) {
                let mut blocks: Vec<_> = target.blocks().cloned().collect();
                blocks.push(props);
                target.set_blocks(blocks);
            }
        }
        // LOD levels.
        let models = std::mem::take(&mut self.lod_models);
        let mut by_group: HashMap<&str, Vec<(usize, &str)>> = HashMap::new();
        for (g, level, m) in &models {
            by_group.entry(g).or_default().push((*level, m));
        }
        let groups: Vec<(String, &Value)> = self
            .doc
            .objects()
            .iter()
            .filter_map(|o| {
                o.arr("components")
                    .iter()
                    .find(|c| c.str("kind") == Some("lod_group"))
                    .map(|c| (o.str("id").unwrap_or("").to_string(), c))
            })
            .collect();
        for (gid, comp) in groups {
            let p = comp.at("props");
            let lods = p.arr("lods");
            let size = p.at("size").as_f64().unwrap_or(1.0).max(1e-3);
            // Distance at which an object of `size` is `h` of the screen high,
            // for a 60 degree vertical field of view.
            let dist = |h: f64| (size / (2.0 * 30f64.to_radians().tan() * h.max(1e-4))) as f32;
            let Some(level0) = lods
                .first()
                .and_then(|l| l.arr("renderers").first())
                .and_then(|r| r.str("object"))
            else {
                continue;
            };
            let Some(path0) = self.names.get(level0).cloned() else {
                continue;
            };
            let mut defs: Vec<LodDef> = Vec::new();
            let mut levels = by_group.get(gid.as_str()).cloned().unwrap_or_default();
            levels.sort();
            for (level, model) in levels {
                let h = lods.get(level - 1).map_or(0.5, |l| {
                    l.at("screen_relative_height").as_f64().unwrap_or(0.5)
                });
                defs.push(LodDef {
                    distance: dist(h),
                    path: Some(model.to_string()),
                    ..LodDef::default()
                });
            }
            if let Some(last) = lods.last() {
                let h = last.at("screen_relative_height").as_f64().unwrap_or(0.0);
                if h > 0.0 {
                    defs.push(LodDef {
                        distance: dist(h),
                        path: None,
                        ..LodDef::default()
                    });
                }
            }
            if let Some(target) = trino_scene::prefab::find_by_name_path(&mut wrapper, &path0)
                && let Some(m) = target.model.as_mut()
            {
                m.lod = defs.into();
                self.sh.report.info(
                    "lod",
                    &self.scope,
                    format!(
                        "`{path0}`: LOD levels start at distances from the group's size, assuming a 60 degree field of view"
                    ),
                );
            }
        }
        *roots = wrapper.children;
    }

    fn props_of(&mut self, t: &PropsTodo, comp: &Value) -> PropsComponent {
        let mut out = PropsComponent {
            kind: t.kind.clone(),
            enabled: comp.at("enabled").as_bool().unwrap_or(true),
            fields: Vec::new(),
        };
        let scope = self.scope.clone();
        for f in comp.arr("fields") {
            let name = f.str("name").unwrap_or("");
            if let Some(keep) = &t.keep
                && !keep.iter().any(|k| k == name)
            {
                continue;
            }
            match self.field_value(f) {
                Ok(v) => out.fields.push(PropField::new(name, v)),
                Err(why) => self.sh.report.info(
                    "props_field",
                    &scope,
                    format!("`{}`: field `{name}` ({why}) is left out", t.path),
                ),
            }
        }
        out
    }

    /// A field of the dump as a props value.
    fn field_value(&mut self, f: &Value) -> Result<PropValue, String> {
        let kind = f.str("kind").unwrap_or("");
        let v = f.at("value");
        if kind == "array" {
            let ek = f.str("element_kind").unwrap_or("");
            let items = v.as_arr().unwrap_or(&[]);
            return self.list_value(ek, items);
        }
        self.scalar_value(kind, f.str("type").unwrap_or(""), v)
    }

    fn scalar_value(&mut self, kind: &str, ty: &str, v: &Value) -> Result<PropValue, String> {
        let f = nums(v);
        Ok(match kind {
            "int" | "char" => {
                let n = v.as_i64().ok_or("not an integer")?;
                PropValue::I32(
                    i32::try_from(n).map_err(|_| format!("{ty} {n} does not fit 32 bits"))?,
                )
            }
            "bool" => PropValue::Bool(v.as_bool().ok_or("not a bool")?),
            "string" => PropValue::Text(v.as_str().ok_or("not a string")?.to_string()),
            "float" => PropValue::F32(v.as_f64().ok_or("not a number")? as f32),
            "enum" => PropValue::I32(v.at("value").as_i64().ok_or("no enum value")? as i32),
            "layer_mask" => PropValue::I32(v.as_u64().unwrap_or(0) as u32 as i32),
            "vec2" | "vec2i" if f.len() == 2 => PropValue::Vec2([f[0] as f32, f[1] as f32]),
            "vec3" | "vec3i" if f.len() == 3 => {
                PropValue::Vec3([f[0] as f32, f[1] as f32, f[2] as f32])
            }
            "quat" if f.len() == 4 => {
                let (e, _) = math::euler_degrees(&math::quat_matrix([f[0], f[1], f[2], f[3]]));
                PropValue::Vec3([e[0] as f32, e[1] as f32, e[2] as f32])
            }
            "color" if f.len() == 4 => {
                let b = color_bytes(&f, 1.0);
                PropValue::Color([
                    b[0],
                    b[1],
                    b[2],
                    (f[3].clamp(0.0, 1.0) * 255.0).round() as u8,
                ])
            }
            "ref" => return self.ref_value(v),
            "curve" => {
                let keys: Vec<[f32; 2]> = v
                    .arr("keys")
                    .iter()
                    .filter_map(|k| {
                        let n = nums(k);
                        (n.len() >= 2).then(|| [n[0] as f32, n[1] as f32])
                    })
                    .collect();
                PropValue::Vec2s(keys)
            }
            other => return Err(format!("{other} has no props type")),
        })
    }

    fn ref_value(&mut self, v: &Value) -> Result<PropValue, String> {
        let r = trino_unity::Reference::of(v);
        match r {
            Some(trino_unity::Reference::Object { id, .. })
            | Some(trino_unity::Reference::Component { object: id, .. }) => {
                let path = self
                    .names
                    .get(id)
                    .ok_or("an object this scene does not have")?;
                Ok(PropValue::Entity(self.relative(path)))
            }
            Some(trino_unity::Reference::Missing) | None => Ok(PropValue::Entity(String::new())),
            Some(trino_unity::Reference::Asset { ty, .. }) => Err(format!(
                "a reference to an asset ({ty}): use a key into a table in the game"
            )),
        }
    }

    /// An entity path as `props` writes it: from the scene root, or `./x`
    /// inside a prefab.
    fn relative(&self, path: &str) -> String {
        if self.mode == Mode::Scene {
            return path.to_string();
        }
        match path.strip_prefix(&self.root_name) {
            Some("") => ".".to_string(),
            Some(rest) => format!(".{rest}"),
            None => path.to_string(),
        }
    }

    fn list_value(&mut self, ek: &str, items: &[Value]) -> Result<PropValue, String> {
        let mut vals = Vec::with_capacity(items.len());
        for it in items {
            vals.push(self.scalar_value(ek, "", it)?);
        }
        macro_rules! collect {
            ($variant:ident, $list:ident) => {{
                let mut out = Vec::new();
                for v in vals {
                    if let PropValue::$variant(x) = v {
                        out.push(x);
                    } else {
                        return Err("a list of mixed types".into());
                    }
                }
                Ok(PropValue::$list(out))
            }};
        }
        match vals.first() {
            None => Ok(PropValue::F32s(Vec::new())),
            Some(PropValue::I32(_)) => collect!(I32, I32s),
            Some(PropValue::F32(_)) => collect!(F32, F32s),
            Some(PropValue::Bool(_)) => collect!(Bool, Bools),
            Some(PropValue::Text(_)) => collect!(Text, Texts),
            Some(PropValue::Vec2(_)) => collect!(Vec2, Vec2s),
            Some(PropValue::Vec3(_)) => collect!(Vec3, Vec3s),
            Some(PropValue::Color(_)) => collect!(Color, Colors),
            Some(PropValue::Entity(_)) => collect!(Entity, Entities),
            Some(_) => Err("a list of lists".into()),
        }
    }
}

/// An override's scalar from Unity's text.
fn parse_scalar(old: &PropValue, text: &str) -> Option<PropValue> {
    Some(match old {
        PropValue::I32(_) => PropValue::I32(text.trim().parse().ok()?),
        PropValue::F32(_) => PropValue::F32(text.trim().parse().ok()?),
        PropValue::Bool(_) => PropValue::Bool(matches!(text.trim(), "1" | "true" | "True")),
        PropValue::Text(_) => PropValue::Text(text.to_string()),
        _ => return None,
    })
}

enum Plan {
    Plain,
    Unpack(String),
    Fit(Fit),
}

struct Fit {
    logical: String,
    overrides: Vec<Override>,
    paths: HashMap<String, String>,
    root_name: String,
}

impl<'a> Shared<'a> {
    /// The prefab file of a document, written on first use.
    pub fn ensure_prefab(&mut self, adoc: &'a Document) -> Option<&PrefabInfo> {
        if !self.prefabs.contains_key(&adoc.guid) {
            let logical = self.prefab_names.get(&adoc.guid)?.clone();
            let none = HashSet::new();
            let out = convert_doc(self, adoc, Mode::Prefab, &none);
            let root = out.roots.into_iter().next()?;
            let single = collect_single_material(&root);
            self.prefabs.insert(
                adoc.guid.clone(),
                PrefabInfo {
                    logical,
                    root,
                    paths: out.names,
                    single_material: single,
                },
            );
        }
        self.prefabs.get(&adoc.guid)
    }

    /// A material of an export as the importer's `MaterialInfo`.
    pub fn material_of(
        &mut self,
        doc: &Document,
        reference: &Value,
        scope: &str,
    ) -> Option<MaterialInfo> {
        self.assets
            .material(&mut self.report, scope, doc, reference)
    }
}

/// The name paths (root first) of entities with one model.
fn collect_single_material(root: &Entity) -> HashSet<String> {
    fn walk(e: &Entity, path: &str, out: &mut HashSet<String>) {
        if e.model.is_some() {
            out.insert(path.to_string());
        }
        for c in &e.children {
            walk(c, &format!("{path}/{}", c.name), out);
        }
    }
    let mut out = HashSet::new();
    walk(root, &root.name, &mut out);
    out
}

// Silence an unused import when no mesh handle is named here.
#[allow(dead_code)]
fn _uses(_: &MeshHandle) {}
