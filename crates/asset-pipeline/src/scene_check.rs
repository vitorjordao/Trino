//! What is wrong with a project's scenes (`cargo xtask scene check`), as
//! data: each problem with its file and, when it is one entity's, the index
//! path of that entity (issue #335, ADR 0104). The command prints them; the
//! editor's Problems tab lists them and a click selects the entity.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use trino_scene::prefab::{Prefab, ambiguous_overrides, first_block_overrides};
use trino_scene::props::KindTypes;
use trino_scene::tags::TagList;
use trino_scene::{
    Entity, Library, Scene, Target, resolve_for, rotation_errors, rotation_mismatches,
};

use crate::Manifest;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// The file is refused: `scene check` fails.
    Error,
    /// Said and not refused: the file does something, maybe not what was
    /// meant.
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub level: Level,
    /// The scene or prefab file, `None` for one of the project's (the
    /// manifest, a material: the message names the file).
    pub file: Option<PathBuf>,
    /// The entity's index path in that file; a prefab's root is `[0]`, as in
    /// the editor. `None` when the problem is the whole file's.
    pub entity: Option<Vec<usize>>,
    /// That entity's name path, empty when there is none.
    pub name: String,
    /// Starts with the name path of what it is about: the entity, or a part
    /// of the prefab it is an instance of.
    pub message: String,
    /// It is one of [`trino_scene::Resolved::warnings`] on the PC: who
    /// resolves the scene as it is edited sees it come and go.
    pub resolved: bool,
    /// It is about this file beside this other one: only a check that reads
    /// both finds it.
    pub across: Option<PathBuf>,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match &self.file {
            Some(file) => write!(f, "{}: {}", file.display(), self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub problems: Vec<Problem>,
    /// The scenes that could be read, with how many items each draws. A level
    /// in several files is one of them, by its own file.
    pub scenes: Vec<(PathBuf, usize)>,
    /// Every file that was looked at, a level's parts too: what is not said
    /// about one of them is not wrong.
    pub files: Vec<PathBuf>,
}

impl Report {
    pub fn errors(&self) -> impl Iterator<Item = &Problem> {
        self.problems.iter().filter(|p| p.level == Level::Error)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Problem> {
        self.problems.iter().filter(|p| p.level == Level::Warning)
    }
}

/// The scene files of a project, by name: every one under `scenes/`, its
/// subfolders too. Hidden folders and links to folders (which may lead back
/// here) are left out.
pub fn scene_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if !name.starts_with('.') {
                    walk(&e.path(), out);
                }
            } else if name.ends_with(".scene.ron") {
                out.push(e.path());
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join("scenes"), &mut out);
    out.sort();
    out
}

/// A check in progress: the project once, then each scene. The scenes share
/// one rule (a kind's key has one type in the whole project), so check them
/// with the same `Checker`.
pub struct Checker<'a> {
    root: &'a Path,
    lib: &'a Library,
    manifest: Option<Manifest>,
    /// A kind's keys have one type in the whole project, not only in one
    /// scene.
    kinds: KindTypes,
    /// The project's levels in several files and the parts of each, found
    /// when the first file is asked for.
    levels: Option<Vec<(PathBuf, Vec<PathBuf>)>>,
    pub report: Report,
}

/// Where the entities of a scene are.
#[derive(Clone, Copy)]
struct Places<'a> {
    /// The scene's own file.
    file: &'a Path,
    /// Of each root of a level in several files, its file and its index in
    /// it; empty for a scene in one.
    roots: &'a [(PathBuf, usize)],
    /// The level's files, its own too; empty for a scene in one.
    files: &'a [PathBuf],
}

impl<'a> Places<'a> {
    fn one(file: &'a Path) -> Places<'a> {
        Places {
            file,
            roots: &[],
            files: &[],
        }
    }

    fn has(&self, file: &Path) -> bool {
        self.file == file || self.files.iter().any(|f| f == file)
    }

    /// The file of the entity at `path`, and where it is there.
    fn of(&self, mut path: Vec<usize>) -> (&'a Path, Vec<usize>) {
        match path.first().and_then(|root| self.roots.get(*root)) {
            Some((file, at)) => {
                path[0] = *at;
                (file, path)
            }
            None => (self.file, path),
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    trino_scene::library::clean(a) == trino_scene::library::clean(b)
}

/// The problems of one file as they are found.
struct FileProblems<'a> {
    places: Places<'a>,
    scene: &'a Scene,
    /// Name path -> the first entity that has it, made when first asked.
    names: Option<HashMap<String, Vec<usize>>>,
    out: Vec<Problem>,
}

impl FileProblems<'_> {
    fn say(&mut self, level: Level, entity: Option<Vec<usize>>, message: String) {
        let entity = entity.or_else(|| self.locate(&message));
        let name = entity.as_ref().and_then(|p| self.scene.draw_name(p));
        let (file, entity) = match entity {
            Some(path) => {
                let (file, path) = self.places.of(path);
                (file, Some(path))
            }
            None => (self.places.file, None),
        };
        self.out.push(Problem {
            level,
            file: Some(file.to_path_buf()),
            entity,
            name: name.unwrap_or_default(),
            message,
            resolved: false,
            across: None,
        });
    }

    fn error(&mut self, entity: Option<&[usize]>, message: String) {
        self.say(Level::Error, entity.map(<[usize]>::to_vec), message);
    }

    /// The entity a message starts with: `name/path: what is wrong`. An
    /// instance's parts are no entities of the scene, so a name path the
    /// scene has not is looked for one level up, down to the instance.
    fn locate(&mut self, message: &str) -> Option<Vec<usize>> {
        let scene = self.scene;
        let names = self.names.get_or_insert_with(|| {
            let mut names = HashMap::new();
            each(
                &scene.entities,
                &mut Vec::new(),
                "",
                &mut |path, name, _| {
                    names.entry(name.to_string()).or_insert(path.to_vec());
                },
            );
            names
        });
        // (A name may have `: ` in it, and so may what is wrong: the longest
        // that is a name wins, and only when none is does a part's count.)
        let cuts = || {
            let ends = message.rmatch_indices(": ").map(|(at, _)| at);
            ends.map(|at| &message[..at])
        };
        // (`post [door #2]`: one block of an entity with several.)
        let entity = |name: &str| {
            let block = || name.strip_suffix(']')?.rsplit_once(" [");
            names.get(name).or_else(|| names.get(block()?.0))
        };
        if let Some(path) = cuts().find_map(entity) {
            return Some(path.clone());
        }
        cuts().find_map(|part| {
            let ups = part.rmatch_indices('/').map(|(at, _)| at);
            ups.map(|at| &part[..at])
                .find_map(|up| names.get(up).cloned())
        })
    }
}

/// Every entity with its index path and its name path, parents first.
fn each(
    list: &[Entity],
    path: &mut Vec<usize>,
    parent: &str,
    f: &mut dyn FnMut(&[usize], &str, &Entity),
) {
    for (i, e) in list.iter().enumerate() {
        path.push(i);
        let name = match parent {
            "" => e.name.clone(),
            _ => format!("{parent}/{}", e.name),
        };
        f(path, &name, e);
        each(&e.children, path, &name, f);
        path.pop();
    }
}

/// The tags `e` has and the project's list does not, and those of what its
/// instance adds, which is in nobody else's file.
fn tags(
    list: &TagList,
    e: &Entity,
    name: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let wrong = list.check(&e.tags).into_iter();
    out.extend(wrong.map(|p| format!("{name}: {p}")));
    let instance = e.prefab.as_ref();
    let Some((inst, prefab)) = instance.and_then(|i| Some((i, prefabs.get(&i.path)?))) else {
        return;
    };
    for (at, added) in inst.added_at(name, &prefab.root.name) {
        each(
            std::slice::from_ref(added),
            &mut Vec::new(),
            &at,
            &mut |_, name, e| tags(list, e, name, prefabs, out),
        );
    }
}

impl<'a> Checker<'a> {
    /// The project itself: what did not load, and its prefabs.
    pub fn new(root: &'a Path, lib: &'a Library) -> Checker<'a> {
        let mut report = Report::default();
        let mut project = |message: String| {
            report.problems.push(Problem {
                level: Level::Error,
                file: None,
                entity: None,
                name: String::new(),
                message,
                resolved: false,
                across: None,
            });
        };
        lib.errors.iter().cloned().for_each(&mut project);
        // A project may have no manifest yet; one that doesn't load is an
        // error (every check below that needs it would pass unseen).
        let path = root.join("assets/manifest.toml");
        let manifest = match Manifest::load(&path) {
            Ok(m) => Some(m),
            Err(e) => {
                if path.is_file() {
                    project(e);
                }
                None
            }
        };
        let mut check = Checker {
            root,
            lib,
            manifest,
            kinds: KindTypes::default(),
            levels: None,
            report,
        };
        for (logical, prefab) in &lib.prefabs {
            let file = Library::prefab_file(root, logical);
            // (A variant's own: its base says what is wrong with the base.)
            let name = logical.rsplit('/').next().unwrap_or(logical);
            check.prefab(&file, &prefab.as_written(name));
        }
        check
    }

    /// A prefab's own: what every instance of it would have wrong.
    fn prefab(&mut self, file: &Path, part: &Entity) {
        let mut scene = Scene::new("");
        scene.entities.push(part.clone());
        let mut found = FileProblems {
            places: Places::one(file),
            scene: &scene,
            names: None,
            out: Vec::new(),
        };
        self.written(&mut found, &HashSet::new());
        // What the editor says of it when it is the document.
        let shown = resolve_for(&scene, self.lib, 0.0, Target::Pc);
        for p in &mut found.out {
            p.resolved = shown.warnings.contains(&p.message);
        }
        self.notes(&mut found);
        self.report.problems.append(&mut found.out);
    }

    /// What the file says, drawn or not: an entity that is hidden is still a
    /// file's mistake. `said` is what `resolve` has said already.
    fn written(&self, found: &mut FileProblems, said: &HashSet<&str>) {
        let (lib, scene) = (self.lib, found.scene);
        let mut own = Vec::new();
        each(
            &scene.entities,
            &mut Vec::new(),
            "",
            &mut |path, name, e| {
                let mut out = Vec::new();
                rotation_errors(e, name, &lib.prefabs, &mut out);
                trino_scene::props::entity_problems(e, name, lib, &mut out);
                if let Some(t) = &lib.tags {
                    tags(t, e, name, &lib.prefabs, &mut out);
                }
                own.extend(out.into_iter().map(|m| (path.to_vec(), m)));
            },
        );
        for (path, message) in own {
            if !said.contains(message.as_str()) {
                found.error(Some(&path), message);
            }
        }
        // And the overrides of what a prefab does not have.
        let all = trino_scene::authored(scene, lib);
        for (i, w) in all.problems.iter().enumerate() {
            if !said.contains(w.as_str()) {
                found.error(all.owner_of(i), w.clone());
            }
        }
    }

    /// Said and not refused: the file does something, on the first part.
    fn notes(&self, found: &mut FileProblems) {
        let prefabs = &self.lib.prefabs;
        let mut own: Vec<(Vec<usize>, String)> = Vec::new();
        each(
            &found.scene.entities,
            &mut Vec::new(),
            "",
            &mut |path, name, e| {
                // (These go down by themselves, and each entity is asked here.)
                let parent = name.strip_suffix(&e.name).unwrap_or_default();
                let parent = parent.strip_suffix('/').unwrap_or(parent);
                let alone = Entity {
                    children: Vec::new(),
                    ..e.clone()
                };
                let mut out = Vec::new();
                ambiguous_overrides(&alone, parent, prefabs, &mut out);
                first_block_overrides(&alone, parent, prefabs, &mut out);
                rotation_mismatches(&alone, parent, prefabs, &mut out);
                own.extend(out.into_iter().map(|m| (path.to_vec(), m)));
            },
        );
        for (path, message) in own {
            found.say(Level::Warning, Some(path), message);
        }
    }

    /// The scene at `file`, read from disk. A level in several files is
    /// checked whole, once, whichever of them is asked for: what one names may
    /// be in another.
    pub fn scene_file(&mut self, file: &Path) {
        let levels = self.levels.get_or_insert_with(|| {
            let clean = |f: PathBuf| trino_scene::library::clean(&f);
            let levels = trino_scene::level::parts_of(&scene_files(self.root)).into_iter();
            let clean_all = |parts: Vec<PathBuf>| parts.into_iter().map(clean).collect();
            levels.map(|(l, parts)| (l, clean_all(parts))).collect()
        });
        let part = trino_scene::library::clean(file);
        let of = levels.iter().filter(|(_, parts)| parts.contains(&part));
        let mut whole: Vec<PathBuf> = of.map(|(level, _)| level.clone()).collect();
        if whole.is_empty() {
            whole.push(file.to_path_buf());
        }
        for level in whole {
            let seen = |f: &PathBuf| same_file(f, &level);
            if !self.report.files.iter().any(seen) {
                self.level_file(&level);
            }
        }
    }

    fn level_file(&mut self, file: &Path) {
        self.report.files.push(file.to_path_buf());
        let text = std::fs::read_to_string(file).map_err(|e| format!("cannot read: {e}"));
        let level = match text.and_then(|t| trino_scene::level::Level::open(file, &t)) {
            Ok(level) => level,
            Err(message) => return self.whole(file, message),
        };
        // (A part of two levels has its own mistakes once.)
        let known = |f: &Path| self.report.files.iter().any(|k| same_file(k, f));
        let again = level.parts.iter().any(|p| known(&p.file));
        let before = self.report.problems.len();
        for part in &level.parts {
            self.report.files.push(part.file.clone());
            if let Some(why) = &part.broken {
                self.whole(file, why.clone());
            }
        }
        let files = level.files(file);
        let places = trino_scene::level::places(&level.scene).into_iter();
        let roots: Vec<(PathBuf, usize)> = match level.parts.is_empty() {
            true => Vec::new(),
            false => places.map(|(f, at)| (files[f].clone(), at)).collect(),
        };
        self.placed(
            Places {
                file,
                roots: &roots,
                files: &files,
            },
            &level.flat(),
        );
        if again {
            let new = self.report.problems.split_off(before);
            let said = |p: &Problem| self.report.problems.contains(p);
            let new: Vec<Problem> = new.into_iter().filter(|p| !said(p)).collect();
            self.report.problems.extend(new);
        }
    }

    /// What is wrong with `file` and with no entity of it.
    fn whole(&mut self, file: &Path, message: String) {
        self.report.problems.push(Problem {
            level: Level::Error,
            file: Some(file.to_path_buf()),
            entity: None,
            name: String::new(),
            message,
            resolved: false,
            across: None,
        });
    }

    /// `scene`, which `file` has or will have.
    pub fn scene(&mut self, file: &Path, scene: &Scene) {
        self.report.files.push(file.to_path_buf());
        self.placed(Places::one(file), scene);
    }

    fn placed(&mut self, places: Places, scene: &Scene) {
        let lib = self.lib;
        let mut found = FileProblems {
            places,
            scene,
            names: None,
            out: Vec::new(),
        };
        let r = resolve_for(scene, lib, 0.0, Target::Pc);
        let drawn: HashSet<&str> = r.warnings.iter().map(String::as_str).collect();
        for t in [
            Target::N64,
            Target::N3ds,
            Target::N64Expanded,
            Target::N3dsNew,
        ] {
            // Only what the console's variants add to the PC's list.
            let console = resolve_for(scene, lib, 0.0, t);
            for (i, w) in console.warnings.iter().enumerate() {
                if !drawn.contains(w.as_str()) {
                    found.error(console.warned(i), format!("[{}] {w}", t.key()));
                }
            }
        }
        for (i, w) in r.warnings.iter().enumerate() {
            found.error(r.warned(i), w.clone());
            found.out.last_mut().expect("just said").resolved = true;
        }
        if let Some(manifest) = &self.manifest {
            platform_problems(scene, lib, manifest, &mut found);
        }
        for (at, w) in trino_scene::anim::scene_problems(self.root, &r.items) {
            found.error(Some(&at), w);
        }
        if let Some(manifest) = &self.manifest {
            for (at, w) in crate::groups::props_asset_problems(scene, lib, manifest) {
                found.error(Some(&at), w);
            }
            for (at, w) in crate::groups::effect_problems(scene, lib, manifest) {
                found.error(Some(&at), w);
            }
        }
        self.notes(&mut found);
        self.written(&mut found, &drawn);
        for item in &r.items {
            let (file, _) = places.of(item.owner.clone());
            let wrong = self.kinds.check(file, item, lib.props_schema.as_ref());
            for (other, message) in wrong {
                // (In another file of one level: `resolve` has said it.)
                if places.has(&other) {
                    continue;
                }
                found.error(Some(&item.owner), message);
                found.out.last_mut().expect("just said").across = Some(other);
            }
        }
        self.report.problems.append(&mut found.out);
        let drawn = (places.file.to_path_buf(), r.items.len());
        self.report.scenes.push(drawn);
    }
}

/// Models a platform draws that its manifest does not bake for it (the
/// draw would silently show nothing there).
fn platform_problems(scene: &Scene, lib: &Library, manifest: &Manifest, found: &mut FileProblems) {
    let mut said: HashSet<(Vec<usize>, String)> = HashSet::new();
    // (target, entity, model) already reported: a tier drawing what its
    // console draws is that console's problem, reported once.
    let mut missing: HashSet<(Target, Vec<usize>, String, String)> = HashSet::new();
    // The hardware tiers too: an `n64_expanded` variant may draw a model
    // only that tier has (issue #54).
    for target in Target::EVERY {
        let r = resolve_for(scene, lib, 0.0, target);
        for item in &r.items {
            let levels = item.lod.iter().filter_map(|l| match &l.draw {
                trino_scene::LodDraw::Model(_, p) => Some(p),
                _ => None,
            });
            for path in item.model.iter().map(|(_, p)| p).chain(levels) {
                let name = path.strip_prefix("models/").unwrap_or(path);
                let Some(decl) = manifest.models.get(name).filter(|d| !d.bakes_for(target)) else {
                    continue;
                };
                let of = |target| {
                    let (entity, model) = (item.name.to_string(), path.to_string());
                    (target, item.owner.clone(), entity, model)
                };
                if target.base() != target && missing.contains(&of(target.base())) {
                    continue;
                }
                missing.insert(of(target));
                let message = format!(
                    "{}: draws `{path}` on {}, but the manifest bakes it only for {} (give the \
                     entity a {} variant)",
                    item.name,
                    target.label(),
                    decl.platforms.as_deref().unwrap_or_default().join(", "),
                    target.key()
                );
                if said.insert((item.owner.clone(), message.clone())) {
                    found.error(Some(&item.owner), message);
                }
            }
        }
    }
}
