//! The project's reusable content, loaded from disk: materials and prefabs
//! by logical path. The editor keeps one `Library` and reloads entries when
//! their files change; tools and tests load one with [`Library::load`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::prefab::{Around, Prefab, PrefabInstance, apply_overrides};
use crate::{Entity, MaterialDef, Scene};

pub const MATERIALS_DIR: &str = "assets/materials";
pub const PREFABS_DIR: &str = "prefabs";
pub const MATERIAL_EXT: &str = ".material.ron";
pub const PREFAB_EXT: &str = ".prefab.ron";

/// Local bounding box of a baked model (`min`, `max`), for `Auto`
/// colliders. Filled by tools that can bake models (xtask, editor);
/// [`Library::load`] leaves it empty.
pub type ModelBounds = ([f32; 3], [f32; 3]);

/// A level of detail the bake made of a model (the manifest's `lods`, issue
/// #376): what `lod: Auto` draws.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelLod {
    /// `models/<name>.lod1`.
    pub path: String,
    /// How far it is from the full mesh, in the model's metres.
    pub error: f32,
    pub tris: usize,
}

/// What is known of a prefab that is another one plus overrides (issue #334),
/// besides its tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrefabVariant {
    /// It has no tree, and why: its base is missing, or comes from it.
    pub broken: Option<String>,
    /// What it changes that is not in its base (any more).
    pub problems: Vec<String>,
    /// The same of its base's props: an error for what writes a scene out.
    pub props: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Library {
    pub materials: BTreeMap<String, MaterialDef>,
    /// Change them with [`Library::insert_prefab`]: a variant's tree is worked
    /// out from its base's.
    pub prefabs: BTreeMap<String, Prefab>,
    /// The prefabs that are variants ([`Library::derive_variants`]).
    pub variants: BTreeMap<String, PrefabVariant>,
    /// `kits/<name>` -> the modular kit (issue #370): what a scene's runs
    /// and loosened parts are read with.
    pub kits: BTreeMap<String, crate::kit::Kit>,
    /// `models/<name>` -> local AABB (see [`ModelBounds`]).
    pub model_bounds: BTreeMap<String, ModelBounds>,
    /// The id of `collision/<name>` -> its `TCOL`, of the models with a
    /// `collision` key: the meshes a run stands on (issue #370). Filled with
    /// `model_bounds`; without it a mesh collider is no ground.
    pub collision: BTreeMap<u32, std::sync::Arc<[u8]>>,
    /// `models/<name>` -> how many submeshes it has (TMDL `SUBM`, issue
    /// #177), for the models that have any. Filled with `model_bounds` by tools that bake
    /// models; with no bounds known the check that an entity's `materials` has one
    /// entry per submesh is skipped.
    pub model_submeshes: BTreeMap<String, usize>,
    /// `foliage/<name>` -> the models its rules file plants
    /// (`assets/foliage/<name>.foliage.ron`, issue #374). A file that does not
    /// parse is not in it: the bake says why.
    pub foliage_species: BTreeMap<String, Vec<String>>,
    /// `models/<name>` -> the levels of detail the bake made of it, nearest
    /// first (issue #376). Filled with `model_bounds`; with no bounds known an
    /// `Auto` chain is not checked and has no level.
    pub model_lods: BTreeMap<String, Vec<ModelLod>>,
    /// The same of the models a platform ([`crate::Target::index`]) makes
    /// other levels of, from a master of its own; they go before `model_lods`
    /// there. For a tool that resolves one library for every platform (the
    /// editor): one that fills a library for each leaves it empty.
    pub own_lods: [BTreeMap<String, Vec<ModelLod>>; 4],
    /// `models/<name>` -> what each of its submeshes is shaded by when the
    /// entity gives the model no material (the manifest's `[models.x] maps`,
    /// issue #365), one entry for a model without submeshes. Filled like
    /// `model_submeshes`; only models that have maps are in it.
    pub model_maps: BTreeMap<String, Vec<Option<trino_core::Surface>>>,
    /// `surfaces/<name>` -> the surface palette's file
    /// (`assets/surfaces/<name>.palette.ron`, issue #367).
    pub surface_palettes: BTreeMap<String, crate::PaletteDef>,
    /// `models/<name>` -> the `surfaces/<name>` the manifest bakes it with
    /// (`[models.x] palette`). Filled like `model_submeshes`.
    pub model_palettes: BTreeMap<String, String>,
    /// `impostors/<name>` -> the baked impostor per platform
    /// ([`crate::Target::index`]; the N64's atlas is smaller). Filled by
    /// tools that read the baked `TIMP` blobs (xtask, the asset bake, the
    /// editor); [`Library::load`] leaves it empty.
    pub impostors: BTreeMap<String, [Option<trino_core::Impostor>; 4]>,
    /// The collision layers (`assets/physics.ron`, issue #66).
    pub physics: crate::physics::PhysicsSettings,
    /// The project's semantic colors (`assets/palettes.ron`, issue #96):
    /// what a model's `Semantic` slot resolves to.
    pub palettes: Option<crate::access::PalettesDef>,
    /// What the project's `props` hold (`assets/props.schema.ron`, issue
    /// #175); `None` without the file, and nothing is checked against it.
    pub props_schema: Option<crate::schema::PropsSchema>,
    /// The tags an entity may have (`assets/tags.ron`, issue #335); `None`
    /// without the file, and a tag is any text.
    pub tags: Option<crate::tags::TagList>,
    /// Files that failed to parse (path: error) — shown, never fatal.
    pub errors: Vec<String>,
}

/// Where the surface palettes are, and what ends their files.
const PALETTES_DIR: &str = "assets/surfaces";
const PALETTE_EXT: &str = ".palette.ron";

fn load_palette(path: &Path) -> Result<crate::PaletteDef, String> {
    let read = std::fs::read_to_string(path).map_err(|e| e.to_string());
    read.and_then(|text| crate::PaletteDef::from_ron(&text))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `prefix/<relative path without ext>` for every `*ext` file under `dir`.
fn scan(dir: &Path, ext: &str, prefix: &str) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(rel) = path
                .strip_prefix(dir)
                .ok()
                .and_then(|r| r.to_str())
                .and_then(|r| r.strip_suffix(ext))
            {
                out.push((format!("{prefix}/{}", rel.replace('\\', "/")), path));
            }
        }
    }
    out.sort();
    out
}

impl Library {
    /// [`MaterialDef::surface`], its palette's tints read from the file.
    pub fn material_surface(&self, def: &MaterialDef) -> Option<trino_core::Surface> {
        let mut surface = def.surface()?;
        if let (Some(used), Some(file)) = (&mut surface.palette, self.material_palette(def)) {
            used.tints = file.default_tints();
        }
        Some(surface)
    }

    /// The palette file `def` names.
    pub fn material_palette(&self, def: &MaterialDef) -> Option<&crate::PaletteDef> {
        self.surface_palettes.get(&def.palette.as_ref()?.set)
    }

    /// The surface palette an entity's model is drawn with (issue #367): the
    /// one its material or a submesh's names, else the one the manifest bakes
    /// the model with.
    pub fn entity_palette(&self, model: &crate::ModelComponent) -> Option<&crate::PaletteDef> {
        let mut materials = model.material.iter().chain(&model.materials);
        let named = materials.find_map(|m| self.material_palette(self.materials.get(m)?));
        named.or_else(|| {
            let baked = self.model_palettes.get(&model.path)?;
            self.surface_palettes.get(baked)
        })
    }

    /// Load every material and prefab under the project root.
    pub fn load(root: &Path) -> Library {
        let mut lib = Library::default();
        match crate::physics::PhysicsSettings::load(root) {
            Ok(p) => lib.physics = p,
            Err(e) => lib.errors.push(e),
        }
        match crate::access::load_palettes(root) {
            Ok(p) => lib.palettes = p,
            Err(e) => lib.errors.push(e),
        }
        match crate::schema::PropsSchema::load(root) {
            Ok(s) => lib.props_schema = s,
            Err(e) => lib.errors.push(e),
        }
        match crate::tags::TagList::load(root) {
            Ok(t) => lib.tags = t,
            Err(e) => lib.errors.push(e),
        }
        for (logical, path) in scan(&root.join(PALETTES_DIR), PALETTE_EXT, "surfaces") {
            match load_palette(&path) {
                Ok(p) => {
                    lib.surface_palettes.insert(logical, p);
                }
                Err(e) => lib.errors.push(e),
            }
        }
        for (logical, path) in scan(&root.join(MATERIALS_DIR), MATERIAL_EXT, "materials") {
            match MaterialDef::load(&path) {
                Ok(m) => {
                    lib.errors.extend(
                        m.problems()
                            .into_iter()
                            .map(|p| format!("{}: {p}", path.display())),
                    );
                    lib.materials.insert(logical, m);
                }
                Err(e) => lib.errors.push(e),
            }
        }
        for (logical, path) in scan(&root.join(PREFABS_DIR), PREFAB_EXT, "prefabs") {
            match Prefab::load(&path) {
                Ok(p) => {
                    lib.prefabs.insert(logical, p);
                }
                Err(e) => lib.errors.push(e),
            }
        }
        lib.load_foliage(root);
        lib.derive_variants();
        for (name, path) in crate::kit::kit_files(root) {
            match crate::kit::Kit::load(&path) {
                Ok(k) => {
                    lib.kits
                        .insert(format!("{}/{name}", crate::kit::KITS_DIR), k);
                }
                Err(e) => lib.errors.push(e),
            }
        }
        lib
    }

    /// Read [`Library::foliage_species`] again from the project's rules files.
    pub fn load_foliage(&mut self, root: &Path) {
        use crate::foliage::{FOLIAGE_DIR, FOLIAGE_SUFFIX, FoliageRules};
        self.foliage_species = scan(&root.join(FOLIAGE_DIR), FOLIAGE_SUFFIX, "foliage")
            .into_iter()
            .filter_map(|(logical, path)| {
                let text = std::fs::read_to_string(path).ok()?;
                let rules = FoliageRules::from_ron(&text).ok()?;
                Some((
                    logical,
                    rules.species.into_iter().map(|s| s.model).collect(),
                ))
            })
            .collect();
    }

    /// File backing a material logical path (`materials/wood`).
    pub fn material_file(root: &Path, logical: &str) -> PathBuf {
        let rel = logical.strip_prefix("materials/").unwrap_or(logical);
        root.join(MATERIALS_DIR)
            .join(format!("{rel}{MATERIAL_EXT}"))
    }

    /// File backing a prefab logical path (`prefabs/tree`).
    pub fn prefab_file(root: &Path, logical: &str) -> PathBuf {
        let rel = logical.strip_prefix("prefabs/").unwrap_or(logical);
        root.join(PREFABS_DIR).join(format!("{rel}{PREFAB_EXT}"))
    }

    /// Logical path for a file on disk, if it is a material, prefab, kit or
    /// surface palette.
    /// `./` components are ignored on both sides (`./prefabs/a` and
    /// `prefabs/a` are the same file to a watcher).
    pub fn logical_for_file(root: &Path, file: &Path) -> Option<String> {
        let file = clean(file);
        let rel = |dir: &str, ext: &str, prefix: &str| {
            file.strip_prefix(clean(&root.join(dir)))
                .ok()?
                .to_str()?
                .strip_suffix(ext)
                .map(|r| format!("{prefix}/{}", r.replace('\\', "/")))
        };
        rel(MATERIALS_DIR, MATERIAL_EXT, "materials")
            .or_else(|| rel(PREFABS_DIR, PREFAB_EXT, "prefabs"))
            .or_else(|| rel(PALETTES_DIR, PALETTE_EXT, "surfaces"))
            .or_else(|| {
                rel(
                    crate::kit::KITS_DIR,
                    crate::kit::KIT_EXT,
                    crate::kit::KITS_DIR,
                )
            })
    }

    /// (Re)load one file into the library; Err keeps the previous entry.
    pub fn reload_file(&mut self, root: &Path, file: &Path) -> Result<Option<String>, String> {
        let Some(logical) = Self::logical_for_file(root, file) else {
            return Ok(None);
        };
        if !file.exists() {
            self.materials.remove(&logical);
            self.kits.remove(&logical);
            self.surface_palettes.remove(&logical);
            if self.prefabs.remove(&logical).is_some() {
                self.derive_from(&logical);
            }
            return Ok(Some(logical));
        }
        if logical.starts_with("materials/") {
            self.materials
                .insert(logical.clone(), MaterialDef::load(file)?);
        } else if logical.starts_with("surfaces/") {
            self.surface_palettes
                .insert(logical.clone(), load_palette(file)?);
        } else if logical.starts_with("kits/") {
            self.kits
                .insert(logical.clone(), crate::kit::Kit::load(file)?);
        } else {
            self.insert_prefab(logical.clone(), Prefab::load(file)?);
        }
        Ok(Some(logical))
    }

    /// The tree an instance expands to: the prefab root with the
    /// instance's overrides applied. Stale override targets are returned.
    pub fn expand(&self, instance: &PrefabInstance) -> Result<(Entity, Vec<String>), String> {
        let prefab = self
            .prefabs
            .get(&instance.path)
            .ok_or_else(|| format!("unknown prefab `{}`", instance.path))?;
        if let Some(why) = self.broken(&instance.path) {
            return Err(format!("prefab `{}`: {why}", instance.path));
        }
        let mut root = prefab.root.clone();
        let stale = apply_overrides(&mut root, &instance.overrides);
        Ok((root, stale))
    }

    /// What is wrong with what an instance changes, besides stale targets,
    /// and with the variants its prefab comes from: what any tool says, and
    /// what stops one that writes the scene out.
    pub(crate) fn instance_problems(&self, inst: &PrefabInstance) -> (Vec<String>, Vec<String>) {
        let (mut said, mut props) = (Vec::new(), Vec::new());
        if let Some(prefab) = self.prefabs.get(&inst.path) {
            for o in &inst.overrides {
                props.extend(o.props_problems(&prefab.root));
                said.extend(o.part_problems(&prefab.root));
            }
        }
        (said, props)
    }

    /// The prefab `logical` and, when it is a variant, the ones it comes from,
    /// one after the other. (The bases of a broken one may go round.)
    fn lineage<'a>(&'a self, logical: &'a str) -> impl Iterator<Item = (&'a str, &'a Prefab)> {
        let named = |name: &'a str| Some((name, self.prefabs.get(name)?));
        std::iter::successors(named(logical), move |(name, prefab)| {
            let base = prefab.base.as_ref().filter(|_| self.broken(name).is_none());
            named(&base?.path)
        })
    }

    /// The same of the variant `logical` and of the ones it comes from.
    pub(crate) fn variant_problems(&self, logical: &str) -> (Vec<String>, Vec<String>) {
        let (mut said, mut props) = (Vec::new(), Vec::new());
        for (name, _) in self.lineage(logical) {
            let Some(v) = self.variants.get(name) else {
                continue;
            };
            let named = |p: &String| of_prefab(name, p);
            said.extend(v.problems.iter().map(named));
            props.extend(v.props.iter().map(named));
        }
        (said, props)
    }

    /// [`Prefab::absolute_refs`] of the prefab `logical` and of the ones it
    /// comes from, each with the prefab whose file says it.
    pub(crate) fn absolute_refs(&self, logical: &str) -> Vec<String> {
        let all = self.lineage(logical);
        all.flat_map(|(name, p)| {
            let refs = p.absolute_refs().into_iter();
            refs.map(move |r| of_prefab(name, &r))
        })
        .collect()
    }

    /// Everything that [`crate::resolve`] and [`crate::authored`] say of a
    /// variant wherever there is an instance of it: what is wrong in its own
    /// file, for a tool that reads that file too.
    pub fn said_of_variants(&self) -> BTreeSet<String> {
        let all = self.variants.iter();
        all.flat_map(|(name, v)| {
            let both = v.problems.iter().chain(&v.props);
            both.map(move |p| of_prefab(name, p))
        })
        .collect()
    }

    /// Tell `f` what `instance` expands to, with its prefab `around` too
    /// meanwhile. Not in a circle, where a scene draws nothing.
    pub(crate) fn inside(
        &self,
        instance: &PrefabInstance,
        around: &mut Around,
        f: impl FnOnce(&Entity, &mut Around),
    ) {
        if around.is_circle(&instance.path) {
            return;
        }
        if let Ok((root, _)) = self.expand(instance) {
            let added = around.enter(instance, &self.prefabs[&instance.path].root, &root);
            f(&root, around);
            around.leave(added);
        }
    }

    /// "Make instance real": replace the prefab link on the entity at
    /// `path` with a copy of the prefab tree (as children, keeping the
    /// entity's own transform and existing children).
    pub fn unpack(&self, scene: &mut Scene, path: &[usize]) -> Result<(), String> {
        let opened = self.open_instance(scene, path)?;
        if let Some(entity) = scene.get_mut(path) {
            entity.children[..=opened.at].rotate_right(1); // The parts first.
        }
        Ok(())
    }

    /// Turn the entity at `path` into a new prefab `logical` (returned, for
    /// the caller to save), replacing it in the scene with an instance at
    /// the same place. The prefab root gets an identity transform; the
    /// instance keeps the entity's.
    pub fn make_prefab(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
        logical: &str,
    ) -> Result<Prefab, String> {
        let entity = scene.get_mut(path).ok_or("no entity at that path")?;
        let mut root = entity.clone();
        root.transform = crate::Transform::default();
        let prefab = Prefab::new(root);
        let name = entity.name.clone();
        let transform = entity.transform;
        let mut instance = Entity::new(name);
        instance.transform = transform;
        instance.part = entity.part;
        instance.prefab = Some(PrefabInstance::new(logical));
        *entity = instance;
        self.insert_prefab(logical, prefab.clone());
        Ok(prefab)
    }
}

fn of_prefab(name: &str, problem: &str) -> String {
    format!("prefab `{name}`: {problem}")
}

/// Drop `.` components (Path comparisons treat a leading `./` as real).
pub fn clean(p: &Path) -> PathBuf {
    p.components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModelComponent, Override};

    #[test]
    fn logical_paths_ignore_dot_prefixes() {
        for root in [Path::new(""), Path::new(".")] {
            for file in [
                "assets/materials/x.material.ron",
                "./assets/materials/x.material.ron",
            ] {
                assert_eq!(
                    Library::logical_for_file(root, Path::new(file)).as_deref(),
                    Some("materials/x"),
                    "{root:?} + {file}"
                );
            }
            assert_eq!(
                Library::logical_for_file(root, Path::new("prefabs/a/b.prefab.ron")).as_deref(),
                Some("prefabs/a/b")
            );
        }
        assert_eq!(
            Library::material_file(Path::new(""), "materials/x"),
            PathBuf::from("assets/materials/x.material.ron")
        );
    }

    fn tree() -> Entity {
        let mut root = Entity::new("tree");
        let mut trunk = Entity::new("trunk").with_model(ModelComponent::new("models/trunk"));
        trunk
            .children
            .push(Entity::new("leaves").with_model(ModelComponent::new("models/leaves")));
        root.children.push(trunk);
        root
    }

    #[test]
    fn apply_overrides_pushes_them_into_the_prefab() {
        let mut lib = Library::default();
        lib.prefabs
            .insert("prefabs/tree".into(), Prefab::new(tree()));
        let mut scene = Scene::new("s");
        let mut inst = Entity::new("tree-1");
        let mut pi = PrefabInstance::new("prefabs/tree");
        pi.overrides.push(crate::Override {
            target: "trunk/leaves".into(),
            tint: Some([10, 200, 10, 255]),
            ..Default::default()
        });
        pi.overrides.push(crate::Override {
            target: "gone".into(),
            visible: Some(false),
            ..Default::default()
        });
        inst.prefab = Some(pi);
        scene.entities.push(inst);
        let given = lib.apply_overrides_to_prefab(&mut scene, &[0]).unwrap();
        assert_eq!(given.prefab, "prefabs/tree");
        assert_eq!(given.stale, vec!["gone".to_string()]);
        let leaves = &given.content.root.children[0].children[0];
        assert_eq!(
            leaves.model.as_ref().unwrap().tint,
            Some([10, 200, 10, 255])
        );
        assert_eq!(
            lib.prefabs["prefabs/tree"], given.content,
            "library updated"
        );
        assert!(
            scene.entities[0]
                .prefab
                .as_ref()
                .unwrap()
                .overrides
                .is_empty()
        );
        assert!(
            lib.apply_overrides_to_prefab(&mut scene, &[0]).is_err(),
            "nothing left"
        );
    }

    #[test]
    fn files_round_trip_through_load() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        Prefab::new(tree())
            .save(&Library::prefab_file(root, "prefabs/nature/tree"))
            .unwrap();
        MaterialDef::default()
            .save(&Library::material_file(root, "materials/wood"))
            .unwrap();
        std::fs::write(root.join("prefabs/broken.prefab.ron"), "(nope").unwrap();
        let lib = Library::load(root);
        assert!(lib.prefabs.contains_key("prefabs/nature/tree"));
        assert!(lib.materials.contains_key("materials/wood"));
        assert_eq!(lib.errors.len(), 1, "{:?}", lib.errors);
        let file = Library::prefab_file(root, "prefabs/nature/tree");
        assert_eq!(
            Library::logical_for_file(root, &file).as_deref(),
            Some("prefabs/nature/tree")
        );
    }

    #[test]
    fn overrides_apply_and_stale_ones_are_reported() {
        let mut lib = Library::default();
        lib.prefabs
            .insert("prefabs/tree".into(), Prefab::new(tree()));
        let mut inst = PrefabInstance::new("prefabs/tree");
        inst.overrides.push(Override {
            target: "trunk/leaves".into(),
            tint: Some([255, 0, 0, 255]),
            ..Override::default()
        });
        inst.overrides.push(Override {
            target: "trunk/gone".into(),
            visible: Some(false),
            ..Override::default()
        });
        let (root, stale) = lib.expand(&inst).unwrap();
        let leaves = &root.children[0].children[0];
        assert_eq!(leaves.model.as_ref().unwrap().tint, Some([255, 0, 0, 255]));
        assert_eq!(stale, vec!["trunk/gone".to_string()]);
    }

    #[test]
    fn make_prefab_then_unpack() {
        let mut lib = Library::default();
        let mut scene = Scene::new("s");
        let mut t = tree();
        t.transform.pos = [5.0, 0.0, 0.0];
        scene.entities.push(t);
        let prefab = lib.make_prefab(&mut scene, &[0], "prefabs/tree").unwrap();
        assert_eq!(prefab.root.transform, crate::Transform::default());
        let inst = &scene.entities[0];
        assert_eq!(inst.prefab.as_ref().unwrap().path, "prefabs/tree");
        assert_eq!(inst.transform.pos, [5.0, 0.0, 0.0]);
        assert!(inst.children.is_empty());

        lib.unpack(&mut scene, &[0]).unwrap();
        let e = &scene.entities[0];
        assert!(e.prefab.is_none());
        assert_eq!(e.children[0].children[0].name, "trunk");
    }
}
