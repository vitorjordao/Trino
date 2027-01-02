//! What is wrong with a project's scenes (`cargo xtask scene check`), as
//! data: each problem with its file and, when it is one entity's, the index
//! path of that entity (issue #335, ADR 0104). The command prints them; the
//! editor's Problems tab lists them and a click selects the entity.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use trino_scene::level::real_file;
use trino_scene::prefab::Prefab;
use trino_scene::props::KindTypes;
use trino_scene::{
    Entity, Library, MapsDef, Resolved, Scene, Target, entity_notes, resolve_for, rotation_errors,
};

use crate::products::{MeshSource, SourceMeshes};
use crate::{Manifest, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// The levels in several files that `file` is a part of and that have the
    /// problem (each is checked whole, and may break a part in its own way):
    /// it is gone when all of them were checked again without it. Empty for a
    /// file that is no part.
    pub levels: Vec<PathBuf>,
    /// `file` is in more levels than one, so which of them have the problem is
    /// part of what is wrong.
    pub shared: bool,
}

impl Problem {
    /// What makes two problems one: all but the levels it is seen in.
    fn same(&self) -> impl std::hash::Hash + Eq + '_ {
        let (file, across) = (self.file.as_deref(), self.across.as_deref());
        (self.level, file, &self.entity, &self.message, across)
    }
}

/// Of each of `new`, which of `old` it is once more: the index of the equal one.
/// What `old` has twice is two things (one entity may have a mistake two
/// times), and the second of `new` is the second of them.
pub fn seen_again<K: std::hash::Hash + Eq>(
    old: impl Iterator<Item = (usize, K)>,
    new: impl Iterator<Item = K>,
) -> Vec<Option<usize>> {
    let mut known: HashMap<K, VecDeque<usize>> = HashMap::new();
    for (i, key) in old {
        known.entry(key).or_default().push_back(i);
    }
    new.map(|key| known.get_mut(&key)?.pop_front()).collect()
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}: ", file.display())?;
        }
        write!(f, "{}", self.message)?;
        if self.shared {
            write!(f, " ({})", in_levels(&self.levels))?;
        }
        Ok(())
    }
}

/// "in the level scenes/valley.scene.ron", for a problem of a part of several.
pub fn in_levels(levels: &[PathBuf]) -> String {
    let names: Vec<String> = levels.iter().map(|l| l.display().to_string()).collect();
    let several = if names.len() > 1 { "s" } else { "" };
    format!("in the level{several} {}", names.join(", "))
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
    manifest: Option<Arc<Manifest>>,
    /// What the products' checks and the camera's baked, by platform: once a
    /// run, whatever the number of scenes (issue #381).
    meshes: BTreeMap<&'static str, SourceMeshes>,
    /// What the scenes resolve for: the builds the project lists
    /// ([`crate::ship::built_platforms`]) and their hardware tiers.
    targets: Vec<Target>,
    /// A kind's keys have one type in the whole project, not only in one
    /// scene.
    kinds: KindTypes,
    /// Whether a model is baked with texture coordinates, for those asked about.
    uvs: HashMap<String, bool>,
    /// Whether a model with `relief_edges` has a skeleton, for those drawn
    /// under a material with `parallax`.
    skinned_relief: HashMap<String, bool>,
    /// The project's levels in several files, found when the first file is
    /// asked for.
    levels: Option<Levels>,
    /// The scenes that were asked for, each with the folder its parts are looked
    /// for in, and the ones that were checked, by all their files. Paths as the
    /// disk has them ([`real_file`]), here and below.
    asked: HashSet<(PathBuf, PathBuf)>,
    checked: HashSet<Vec<PathBuf>>,
    /// All of [`Report::files`], under the name each has there: a file that is
    /// reached by another path too is that one.
    looked: HashMap<PathBuf, PathBuf>,
    /// What is wrong in a variant's own file: said there, and not of every
    /// file with an instance of it.
    of_variants: BTreeSet<String>,
    palette_models: PaletteModels,
    pub report: Report,
}

/// Which levels have a file as a part.
struct Levels {
    /// The project's folder, as the disk has it.
    root: PathBuf,
    /// A part -> the levels that list it.
    of: HashMap<PathBuf, Vec<PathBuf>>,
    /// The levels in it, by all their files: a link beside a level is that
    /// level, and one in another folder has the parts that are there.
    known: HashSet<Vec<PathBuf>>,
    /// The folders whose scenes were read already.
    folders: HashSet<PathBuf>,
}

impl Levels {
    /// The ones of the project at `root` that are under `scenes/`.
    fn new(root: &Path) -> Levels {
        let files = scene_files(root);
        let folders: HashSet<&Path> = files.iter().filter_map(|f| f.parent()).collect();
        let mut levels = Levels {
            root: real_file(root),
            of: HashMap::new(),
            known: HashSet::new(),
            folders: folders.into_iter().map(real_file).collect(),
        };
        levels.read(&files);
        levels
    }

    fn read(&mut self, files: &[PathBuf]) {
        for (level, parts) in trino_scene::level::parts_of(files) {
            let all: Vec<PathBuf> = std::iter::once(&level)
                .chain(&parts)
                .map(|f| real_file(f))
                .collect();
            if !self.known.insert(all.clone()) {
                continue;
            }
            for part in all.into_iter().skip(1) {
                let of = self.of.entry(part).or_default();
                if !of.contains(&level) {
                    of.push(level.clone());
                }
            }
        }
    }

    /// The levels `file` is a part of. A part is in its level's folder or
    /// below it, so one that is not under `scenes/` has its level in a folder
    /// above, up to `root`, the project's: those are read when they are first
    /// needed. A file that is in no project is in no level.
    fn of(&mut self, root: &Path, file: &Path) -> Vec<PathBuf> {
        let folder = real_file(file.parent().unwrap_or(Path::new("")));
        for up in folder.ancestors() {
            let Ok(below) = up.strip_prefix(&self.root) else {
                break;
            };
            if self.folders.insert(up.to_path_buf()) {
                // (Named as the project's other files are.)
                let entries = std::fs::read_dir(root.join(below).join("."));
                let entries = entries.into_iter().flatten().flatten();
                let scenes = entries.map(|e| root.join(below).join(e.file_name()));
                let mut scenes: Vec<PathBuf> = scenes
                    .filter(|f| f.to_string_lossy().ends_with(".scene.ron") && f.is_file())
                    .collect();
                scenes.sort();
                self.read(&scenes);
            }
        }
        self.of.get(&real_file(file)).cloned().unwrap_or_default()
    }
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

    /// Is `file` another one of this level?
    fn has(&self, file: &Path) -> bool {
        self.files.iter().any(|f| f == file)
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

/// What [`resolve_for`] says of a scene, for the rules that would say it again:
/// each message with its entity, for two of them may have one name in two files
/// of a level.
#[derive(Default)]
struct Said<'a> {
    of: HashSet<(&'a [usize], &'a str)>,
    all: HashSet<&'a str>,
}

impl<'a> Said<'a> {
    fn by(r: &'a Resolved) -> Said<'a> {
        let mut said = Said::default();
        for (i, w) in r.warnings.iter().enumerate() {
            said.all.insert(w);
            said.of.extend(r.warned(i).map(|owner| (owner, w.as_str())));
        }
        said
    }

    /// (What is wrong with a prefab's own file is said once, of the first
    /// instance that shows it.)
    fn has(&self, owner: Option<&[usize]>, message: &str) -> bool {
        match owner.filter(|_| !message.starts_with("prefab `")) {
            Some(owner) => self.of.contains(&(owner, message)),
            None => self.all.contains(message),
        }
    }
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
            levels: Vec::new(),
            shared: false,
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
        trino_scene::tally::visit();
        f(path, &name, e);
        each(&e.children, path, &name, f);
        path.pop();
    }
}

/// `f` over `e`, itself, and all that its instance adds, which is in nobody
/// else's file: with the name path each has in the scene.
fn with_added(
    e: &Entity,
    name: &str,
    prefabs: &BTreeMap<String, Prefab>,
    f: &mut dyn FnMut(&str, &Entity),
) {
    f(name, e);
    let instance = e.prefab.as_ref();
    let Some((inst, prefab)) = instance.and_then(|i| Some((i, prefabs.get(&i.path)?))) else {
        return;
    };
    for (at, added) in inst.added_at(name, &prefab.root.name) {
        let list = std::slice::from_ref(added);
        each(list, &mut Vec::new(), &at, &mut |_, name, e| {
            with_added(e, name, prefabs, f)
        });
    }
}

/// Every `"sprites/.."` a RON text names.
fn sprite_names(ron: &str) -> impl Iterator<Item = String> + '_ {
    ron.split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| s.starts_with("sprites/"))
        .map(str::to_string)
}

impl<'a> Checker<'a> {
    /// The project itself: what did not load, and its prefabs.
    pub fn new(root: &'a Path, lib: &'a Library) -> Checker<'a> {
        let mut report = Report::default();
        let mut say = |level: Level, message: String| {
            report.problems.push(Problem {
                level,
                file: None,
                entity: None,
                name: String::new(),
                message,
                resolved: false,
                across: None,
                levels: Vec::new(),
                shared: false,
            });
        };
        let mut project = |message: String| say(Level::Error, message);
        // A project may have no manifest yet; one that doesn't load is an
        // error (every check below that needs it would pass unseen).
        let path = root.join("assets/manifest.toml");
        let manifest = match Manifest::load(&path) {
            Ok(m) => Some(Arc::new(m)),
            Err(e) => {
                if path.is_file() {
                    project(e);
                }
                None
            }
        };
        lib.errors.iter().cloned().for_each(&mut project);
        relief_problems(root, lib, manifest.as_deref())
            .into_iter()
            .for_each(&mut project);
        if let Some(m) = &manifest {
            material_problems(lib, m).into_iter().for_each(&mut project);
            model_map_problems(root, m)
                .into_iter()
                .for_each(&mut project);
            for note in console_map_notes(root, lib, m) {
                say(Level::Warning, note);
            }
        }
        let built = crate::ship::built_platforms(root);
        let targets = Target::EVERY
            .into_iter()
            .filter(|t| built.contains(&Platform::of(*t)))
            .collect();
        let mut check = Checker {
            root,
            lib,
            manifest,
            meshes: BTreeMap::new(),
            targets,
            kinds: KindTypes::default(),
            uvs: HashMap::new(),
            skinned_relief: HashMap::new(),
            levels: None,
            asked: HashSet::new(),
            checked: HashSet::new(),
            looked: HashMap::new(),
            of_variants: lib.said_of_variants(),
            palette_models: PaletteModels::new(),
            report,
        };
        if let Some(manifest) = &check.manifest {
            for (name, material) in &lib.materials {
                for sprite in sprite_names(&material.to_ron()) {
                    if manifest.is_palette_only(&sprite) {
                        check.report.problems.push(Problem {
                            level: Level::Error,
                            file: None,
                            entity: None,
                            name: String::new(),
                            message: format!(
                                "material `{name}` draws `{sprite}`, which is `palette_only`: it \
                                 is not baked"
                            ),
                            resolved: false,
                            across: None,
                            levels: Vec::new(),
                            shared: false,
                        });
                    }
                }
            }
        }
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
        self.written(&mut found, &Said::default());
        self.undeclared(&mut found);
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
    fn written(&self, found: &mut FileProblems, said: &Said) {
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
                with_added(e, name, &lib.prefabs, &mut |name, e| {
                    out.extend(trino_scene::carried_problems(e, name));
                    let wrong = lib.tags.iter().flat_map(|t| t.check(&e.tags));
                    out.extend(wrong.map(|p| format!("{name}: {p}")));
                });
                own.extend(out.into_iter().map(|m| (path.to_vec(), m)));
            },
        );
        for (path, message) in own {
            if !said.has(Some(&path), &message) {
                found.error(Some(&path), message);
            }
        }
        // And the overrides of what a prefab does not have.
        let all = trino_scene::authored(scene, lib);
        for (i, w) in all.problems.iter().enumerate() {
            if !said.has(all.owner_of(i), w) && !self.of_variants.contains(w) {
                found.error(all.owner_of(i), w.clone());
            }
        }
    }

    /// The effects of the file, and of the prefabs it instances, that the
    /// manifest does not declare.
    fn undeclared(&self, found: &mut FileProblems) {
        let Some(manifest) = &self.manifest else {
            return;
        };
        for (at, w) in crate::groups::effect_problems(found.scene, self.lib, manifest) {
            found.error(Some(&at), w);
        }
    }

    /// Said and not refused: the file does something, on the first part, or
    /// says a thing that every version took for nothing.
    fn notes(&self, found: &mut FileProblems) {
        let prefabs = &self.lib.prefabs;
        let mut own: Vec<(Vec<usize>, String)> = Vec::new();
        each(
            &found.scene.entities,
            &mut Vec::new(),
            "",
            &mut |path, name, e| {
                let mut out = Vec::new();
                entity_notes(e, name, prefabs, &mut out);
                own.extend(out.into_iter().map(|m| (path.to_vec(), m)));
            },
        );
        for (path, message) in own {
            found.say(Level::Warning, Some(path), message);
        }
    }

    /// The scene at `file`, read from disk. A level in several files is
    /// checked whole, once, whichever of them is asked for: what one names may
    /// be in another. So a part has every level it is in checked, and a part
    /// that is a level itself, which is in none, is checked by itself.
    pub fn scene_file(&mut self, file: &Path) {
        let mut next = self.levels_of(file);
        if next.is_empty() {
            next.push(file.to_path_buf());
        }
        let mut at = 0;
        while at < next.len() {
            if self.ask(&next[at]) {
                let alone = self.level_file(&next[at]);
                next.extend(alone);
            }
            at += 1;
        }
    }

    fn levels_of(&mut self, file: &Path) -> Vec<PathBuf> {
        let levels = self.levels.get_or_insert_with(|| Levels::new(self.root));
        levels.of(self.root, file)
    }

    /// The scene at `file` is asked for. False when it was, under any name in
    /// its folder.
    fn ask(&mut self, file: &Path) -> bool {
        let folder = real_file(file.parent().unwrap_or(Path::new("")));
        self.asked.insert((real_file(file), folder))
    }

    /// `file` is in the report. False when it was.
    fn look(&mut self, file: &Path) -> bool {
        let mut new = false;
        self.looked.entry(real_file(file)).or_insert_with(|| {
            new = true;
            self.report.files.push(file.to_path_buf());
            file.to_path_buf()
        });
        new
    }

    /// The name `file` has in the report: the one it was first looked at by.
    fn named(&self, file: &Path) -> PathBuf {
        let known = self.looked.get(&real_file(file));
        known.map_or_else(|| file.to_path_buf(), PathBuf::clone)
    }

    /// The scene whose own file is at `path`, with its parts. Returns the ones
    /// among those that are levels, which are not in it.
    fn level_file(&mut self, path: &Path) -> Vec<PathBuf> {
        let mut again = !self.look(path);
        let file = self.named(path);
        let before = self.report.problems.len();
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read: {e}"));
        let level = match text.and_then(|t| trino_scene::level::Level::open(path, &t)) {
            Ok(level) => level,
            Err(why) => {
                let parts = self.unread(path, why);
                if again {
                    self.once(before);
                }
                let levels = trino_scene::level::parts_of(&parts).into_iter();
                return levels.map(|(level, _)| level).collect();
            }
        };
        let files = level.files(path);
        // (A link in another folder to a scene that has no parts, or the same.)
        let real: Vec<PathBuf> = files.iter().map(|f| real_file(f)).collect();
        if !self.checked.insert(real) {
            return Vec::new();
        }
        // The parts in the level, each with whether it is in another too.
        let mut parts: HashMap<PathBuf, bool> = HashMap::new();
        for part in level.parts.iter().filter(|p| p.file.is_file()) {
            let new = self.look(&part.file);
            if part.broken.is_none() || part.own_problem().is_some() {
                again |= !new;
                let shared = self.levels_of(&part.file).len() > 1;
                parts.insert(self.named(&part.file), shared);
            }
        }
        for part in &level.parts {
            match (part.own_problem(), &part.broken) {
                (Some(why), _) => {
                    self.unread(&part.file, why.into());
                }
                (None, Some(why)) => self.whole(&file, why.clone()),
                (None, None) => {}
            }
        }
        let alone = level.parts.iter().filter(|p| p.is_level());
        let alone = alone.map(|p| p.file.clone()).collect();
        let files: Vec<PathBuf> = files.iter().map(|f| self.named(f)).collect();
        let places = trino_scene::level::places(&level.scene).into_iter();
        let roots: Vec<(PathBuf, usize)> = match level.parts.is_empty() {
            true => Vec::new(),
            false => places.map(|(f, at)| (files[f].clone(), at)).collect(),
        };
        let items = self.placed(
            Places {
                file: &file,
                roots: &roots,
                files: &files,
            },
            &level.flat(),
        );
        self.report.scenes.push((path.to_path_buf(), items));
        for p in &mut self.report.problems[before..] {
            if let Some(shared) = p.file.as_ref().and_then(|f| parts.get(f)) {
                p.levels.push(path.to_path_buf());
                p.shared = *shared;
            }
        }
        if again {
            self.once(before);
        }
        alone
    }

    /// The text of the file at `path` is no scene, and `why`. What it lists as its
    /// parts, which is returned, is in it still, and alone would seem to have
    /// mistakes it has not: it is not checked, and that is said.
    fn unread(&mut self, path: &Path, why: String) -> Vec<PathBuf> {
        let level = trino_scene::level::parts_of(&[path.to_path_buf()]);
        let said = match level.is_empty() {
            true => "",
            false => " (its parts are not checked in it until this is mended)",
        };
        self.whole(&self.named(path), format!("{why}{said}"));
        level.into_iter().flat_map(|(_, parts)| parts).collect()
    }

    /// The problems from `new` on that were said already are the same ones, in
    /// one more level: a mistake of a part is one problem of all its levels.
    fn once(&mut self, new: usize) {
        let new = self.report.problems.split_off(new);
        let old = &mut self.report.problems;
        let known = {
            let old = old.iter().enumerate().map(|(i, p)| (i, p.same()));
            seen_again(old, new.iter().map(Problem::same))
        };
        for (p, known) in new.into_iter().zip(known) {
            match known {
                Some(i) => old[i].levels.extend(p.levels),
                None => old.push(p),
            }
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
            levels: Vec::new(),
            shared: false,
        });
    }

    /// How many models the products' checks have baked so far.
    pub fn baked_models(&self) -> usize {
        self.meshes.values().map(SourceMeshes::baked_count).sum()
    }

    /// A camera inside a solid or under a surface it then does not see.
    fn cameras(&mut self, scene: &Scene, r: &Resolved, found: &mut FileProblems) {
        let assets = self.root.join("assets");
        let meshes = self.manifest.as_ref().map(|m| {
            self.meshes
                .entry(Platform::Pc.key())
                .or_insert_with(|| SourceMeshes::new(&assets, Target::Pc, m.clone()))
                .of(Target::Pc)
        });
        let source = meshes.as_ref().map(|m| m as &dyn MeshSource);
        let wrong = crate::camera_check::problems(&scene.environment, r, self.lib, source);
        for (at, w) in wrong {
            found.say(Level::Warning, Some(at), w);
        }
    }

    /// `scene`, which `file` has or will have.
    pub fn scene(&mut self, file: &Path, scene: &Scene) {
        self.look(file);
        self.ask(file);
        self.checked.insert(vec![real_file(file)]);
        let items = self.placed(Places::one(&self.named(file)), scene);
        self.report.scenes.push((file.to_path_buf(), items));
    }

    /// What is wrong in `scene`. Returns how many items it draws.
    fn placed(&mut self, places: Places, scene: &Scene) -> usize {
        let lib = self.lib;
        let mut found = FileProblems {
            places,
            scene,
            names: None,
            out: Vec::new(),
        };
        let r = resolve_for(scene, lib, 0.0, Target::Pc);
        let drawn = Said::by(&r);
        // What an entity carries is the same everywhere: `written` says what
        // is wrong with it, of no platform.
        let mut carried = HashSet::new();
        each(&scene.entities, &mut Vec::new(), "", &mut |_, name, e| {
            with_added(e, name, &lib.prefabs, &mut |name, e| {
                carried.extend(trino_scene::carried_problems(e, name))
            });
        });
        for &t in self.targets.iter().filter(|t| **t != Target::Pc) {
            // Only what the platform's variants add to the PC's list.
            let there = resolve_for(scene, lib, 0.0, t);
            for (i, w) in there.warnings.iter().enumerate() {
                let elsewhere = carried.contains(w) || self.of_variants.contains(w);
                if !drawn.has(there.warned(i), w) && !elsewhere {
                    found.error(there.warned(i), format!("[{}] {w}", t.key()));
                }
            }
            // (The same for what is said and not refused.)
            for (i, n) in there.notes.iter().enumerate() {
                if !r.notes.contains(n) {
                    let at = there.noted(i).map(<[usize]>::to_vec);
                    found.say(Level::Warning, at, format!("[{}] {n}", t.key()));
                }
            }
        }
        for (i, w) in r.warnings.iter().enumerate() {
            if self.of_variants.contains(w) {
                continue;
            }
            found.error(r.warned(i), w.clone());
            found.out.last_mut().expect("just said").resolved = true;
        }
        for (i, n) in r.notes.iter().enumerate() {
            let at = r.noted(i).map(<[usize]>::to_vec);
            found.say(Level::Warning, at, n.clone());
            found.out.last_mut().expect("just said").resolved = true;
        }
        for (level, owner, message) in shell_problems(&r) {
            found.say(level, Some(owner), message);
            found.out.last_mut().expect("just said").resolved = true;
        }
        if let Some(manifest) = &self.manifest {
            let made = platform_problems(scene, lib, manifest, &self.targets, &mut found);
            product_problems(self.root, manifest, &mut self.meshes, made, lib, &mut found);
            unread_maps(self.root, &r.items, manifest, &mut self.uvs, &mut found);
            skinned_relief_problems(
                self.root,
                &r.items,
                manifest,
                &mut self.skinned_relief,
                &mut found,
            );
        }
        if let Some(manifest) = &self.manifest {
            palette_problems(
                self.root,
                &r.items,
                manifest,
                &mut self.palette_models,
                &mut found,
            );
        }
        self.cameras(scene, &r, &mut found);
        if let Some(wind) = &scene.environment.wind {
            for problem in wind.problems() {
                found.say(Level::Error, None, problem);
            }
        }
        for (at, w) in trino_scene::anim::scene_problems(self.root, &r.items) {
            found.error(Some(&at), w);
        }
        if let Some(manifest) = &self.manifest {
            for (at, w) in crate::groups::props_asset_problems(scene, lib, manifest) {
                found.error(Some(&at), w);
            }
            for w in crate::groups::texture_problems(scene, lib, manifest) {
                found.error(None, w);
            }
        }
        if let Some(manifest) = &self.manifest {
            for item in &r.items {
                if let Some(s) = &item.sprite
                    && manifest.is_palette_only(&s.path)
                {
                    found.error(
                        Some(&item.owner),
                        format!(
                            "{}: draws `{}`, which is `palette_only`: it is not baked",
                            item.name, s.path
                        ),
                    );
                }
            }
        }
        floating(lib, &r, &mut found);
        plant_problems(self.root, lib, &r, &mut found);
        if let Some(manifest) = &self.manifest {
            unlisted_products(self.root, manifest, &r, &mut found);
        }
        cut_limits(scene, lib, &mut found);
        self.undeclared(&mut found);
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
        r.items.len()
    }
}

/// A `relief_mm` beside a normal map that no model's `relief_edges` reads
/// (issue #368): it does nothing.
fn relief_problems(root: &Path, lib: &Library, manifest: Option<&Manifest>) -> Vec<String> {
    // A manifest that does not load says so itself, and then nobody knows
    // which materials a strip reads.
    let Some(manifest) = manifest else {
        return Vec::new();
    };
    let read = |logical: &str| {
        manifest.models.values().any(|d| {
            let edges = d.relief_edges.as_ref();
            edges.is_some_and(|r| {
                Library::material_file(root, &r.material) == Library::material_file(root, logical)
            })
        })
    };
    lib.materials
        .iter()
        .filter(|(logical, def)| {
            def.maps.as_ref().is_some_and(MapsDef::relief_beside_normal) && !read(logical)
        })
        .map(|(logical, _)| {
            let file = Library::material_file(root, logical);
            format!("{}: {}", file.display(), MapsDef::RELIEF_BESIDE_NORMAL)
        })
        .collect()
}

/// The shell of a house with an interior (issue #377, ADR 0133), checked in
/// a level with an exterior cell. Refused: a doorway that stops short of a
/// room it joins, and two rooms a doorway joins whose boxes do not meet (an
/// eye in that gap is in no room, so it sees only the street). Said: a
/// doorway thinner than 10 cm, a room whose box stops short of the outer face
/// of its doorway to the street, and a model of the street inside a room
/// (indoors it would be drawn only through a door or a window) by more than
/// the wall's thickness, which that doorway spans.
fn shell_problems(r: &Resolved) -> Vec<(Level, Vec<usize>, String)> {
    use trino_core::vis::{NO_TURN, turn_of};
    use trino_core::{Vec3, VisFlags};
    const THIN: f32 = 0.1;
    // What two boxes may be apart and still meet.
    const GAP: f32 = 0.01;
    // Cells in cell order: name, centre, half extents, turn.
    let cells: Vec<_> = r
        .items
        .iter()
        .filter(|i| i.vis.is_some_and(|v| v.is_cell()))
        .map(|i| {
            let v = i.vis.expect("a cell");
            let turn = if v.flags().has(VisFlags::TURNED) {
                turn_of(&i.matrix)
            } else {
                NO_TURN
            };
            (i, v.half(), turn, v.flags().has(VisFlags::EXTERIOR))
        })
        .collect();
    let Some(exterior) = cells.iter().position(|c| c.3) else {
        return Vec::new();
    };
    // `p` along cell `c`'s axes, from its centre.
    let local = |c: usize, p: Vec3| {
        let (item, _, turn, _) = &cells[c];
        let d = p - item.matrix.transform_point(Vec3::ZERO);
        Vec3::new(
            d.x * turn[0] + d.z * turn[1],
            d.y,
            d.z * turn[0] - d.x * turn[1],
        )
    };
    // How far `p` is past cell `c`'s box (negative: inside, by how much).
    let past = |c: usize, p: Vec3| {
        let (l, h) = (local(c, p), cells[c].1);
        (l.x.abs() - h.x).max(l.y.abs() - h.y).max(l.z.abs() - h.z)
    };
    // Whether the boxes of cells `a` and `b` meet or overlap: no axis of
    // either separates them.
    let meet = |a: usize, b: usize| {
        let (ia, ha, ta, _) = &cells[a];
        let (ib, hb, tb, _) = &cells[b];
        let apart = ib.matrix.transform_point(Vec3::ZERO) - ia.matrix.transform_point(Vec3::ZERO);
        let axes = [ta, tb].map(|t| [(t[0], t[1]), (-t[1], t[0])]);
        let reach = |h: &Vec3, t: &[f32; 2], n: (f32, f32)| {
            h.x * (t[0] * n.0 + t[1] * n.1).abs() + h.z * (t[0] * n.1 - t[1] * n.0).abs()
        };
        apart.y.abs() <= ha.y + hb.y + GAP
            && axes.as_flattened().iter().all(|&n| {
                (apart.x * n.0 + apart.z * n.1).abs() <= reach(ha, ta, n) + reach(hb, tb, n) + GAP
            })
    };
    // How thick each room's wall to the street is: its thickest doorway there.
    let mut walls = vec![GAP; cells.len()];
    for v in r.items.iter().filter_map(|i| i.vis) {
        if let Some((a, b)) = v.ends() {
            let (a, b, h) = (usize::from(a), usize::from(b), v.half());
            let thick = h.x.min(h.y).min(h.z) * 2.0;
            for (room, other) in [(a, b), (b, a)] {
                if other == exterior && room < cells.len() {
                    walls[room] = walls[room].max(thick);
                }
            }
        }
    }
    let mut out = Vec::new();
    for item in &r.items {
        let origin = item.matrix.transform_point(Vec3::ZERO);
        match item.vis.map(|v| (v, v.ends())) {
            Some((v, Some((a, b)))) => {
                let h = v.half();
                let thin = h.x.min(h.y).min(h.z);
                if thin * 2.0 < THIN - 1e-4 {
                    out.push((
                        Level::Warning,
                        item.owner.clone(),
                        format!(
                            "{}: a doorway {:.2} m thick: make the walls and the portal at least \
                             {THIN} m, or light and shadow show through a crack",
                            item.name,
                            thin * 2.0
                        ),
                    ));
                }
                for end in [usize::from(a), usize::from(b)] {
                    if end != exterior && end < cells.len() && past(end, origin) > thin + GAP {
                        out.push((
                            Level::Error,
                            item.owner.clone(),
                            format!(
                                "{}: the portal does not reach the room `{}`: an eye in the gap \
                                 between them is in the street",
                                item.name, cells[end].0.name
                            ),
                        ));
                    }
                }
                let (a, b) = (usize::from(a), usize::from(b));
                // The face of a doorway to the street that is away from
                // its room: the outer face of the wall.
                let room = match (a == exterior, b == exterior) {
                    (false, true) => Some(a),
                    (true, false) => Some(b),
                    _ => None,
                };
                if let Some(room) = room.filter(|&c| c < cells.len())
                    && past(room, origin) <= thin + GAP
                {
                    let turn = if v.flags().has(VisFlags::TURNED) {
                        turn_of(&item.matrix)
                    } else {
                        NO_TURN
                    };
                    let axis = if thin == h.y {
                        Vec3::new(0.0, 1.0, 0.0)
                    } else if thin == h.x {
                        Vec3::new(turn[0], 0.0, turn[1])
                    } else {
                        Vec3::new(-turn[1], 0.0, turn[0])
                    };
                    let away = origin - cells[room].0.matrix.transform_point(Vec3::ZERO);
                    let along = away.x * axis.x + away.y * axis.y + away.z * axis.z;
                    let face = origin + axis * if along < 0.0 { -thin } else { thin };
                    let short = past(room, face);
                    if short > GAP {
                        out.push((
                            Level::Warning,
                            item.owner.clone(),
                            format!(
                                "{}: the room `{}` stops {short:.2} m short of the doorway's \
                                 outer face: an eye in the wall beside it is in the street — \
                                 make the room's box reach the outer face of its walls",
                                item.name, cells[room].0.name
                            ),
                        ));
                    }
                }
                let rooms = a != exterior && b != exterior && a.max(b) < cells.len();
                if rooms && !meet(a, b) {
                    out.push((
                        Level::Error,
                        item.owner.clone(),
                        format!(
                            "{}: the rooms `{}` and `{}` do not meet: an eye in the wall beside \
                             the doorway is in no room and sees only the street — make their \
                             boxes meet inside the wall",
                            item.name, cells[a].0.name, cells[b].0.name
                        ),
                    ));
                }
            }
            _ if item.model.is_some() && usize::from(item.cell) == exterior => {
                let room = (0..cells.len()).find(|&c| c != exterior && past(c, origin) < -walls[c]);
                if let Some(room) = room {
                    out.push((
                        Level::Warning,
                        item.owner.clone(),
                        format!(
                            "{}: inside the room `{}` but the street's: indoors it is drawn only \
                             through a door or a window — make it a child of the room if it \
                             belongs there",
                            item.name, cells[room].0.name
                        ),
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

/// The maps and layers of the project's materials against the manifest (issue
/// #365): a picture it does not declare, and one whose `kind` is another's. A
/// normal map read as a color was averaged and compressed as one, and a color
/// read as a normal map tilts the light at random.
pub fn material_problems(lib: &Library, manifest: &Manifest) -> Vec<String> {
    use crate::texture::TexKind;
    let mut out = Vec::new();
    for (logical, def) in &lib.materials {
        for (field, path) in def.sprites() {
            let name = path.strip_prefix("sprites/").unwrap_or(path);
            let decl = manifest.sprites.get(name);
            let map = field.strip_prefix("maps.");
            let want = match map {
                Some("normal") => TexKind::Normal,
                Some("orm") => TexKind::Orm,
                Some("height") => TexKind::Height,
                _ if field == "layers.mask" => TexKind::Mask,
                _ => TexKind::Color,
            };
            let is = match decl.map(|d| d.tex_kind()) {
                Some(kind) => kind,
                // (A plain texture nobody declares was never said here.)
                None if map.is_none() && !field.starts_with("layers.") => continue,
                None => {
                    out.push(format!(
                        "{logical}: {field} `{path}` is not in the manifest"
                    ));
                    continue;
                }
            };
            // A control picture may be a color texture, as it always was.
            if is == want || (want == TexKind::Mask && is == TexKind::Color) {
                continue;
            }
            let be = |k: TexKind| match k {
                TexKind::Color => "a color texture".to_string(),
                k => format!("a `{}` map", k.name()),
            };
            let fix = match want {
                TexKind::Color => format!("take `kind` out of [sprites.{name}]"),
                k => format!("set kind = \"{}\" on [sprites.{name}]", k.name()),
            };
            out.push(format!("{logical}: {field} `{path}` is {}: {fix}", be(is)));
        }
    }
    out
}

/// `[models.x] maps` keys that are no material of the model's file: nothing
/// would be shaded by them.
pub fn model_map_problems(root: &Path, manifest: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    for (name, decl) in manifest.models.iter().filter(|(_, d)| !d.maps.is_empty()) {
        let Ok(source) = crate::resolve_source(&root.join("assets"), Platform::Pc, &decl.file)
        else {
            continue;
        };
        // (None: not a glTF, one surface whatever its name.)
        let names = crate::model::material_names(&source);
        if names.is_empty() {
            continue;
        }
        let known = |key: &str| {
            let place = key.strip_prefix('#').and_then(|n| n.parse::<usize>().ok());
            key == "#default"
                || place.is_some_and(|i| i < names.len())
                || names.iter().any(|n| n == key)
        };
        for key in decl.maps.keys().filter(|k| !known(k)) {
            out.push(format!(
                "[models.{name}] maps: `{key}` is no material of {} (it has {})",
                decl.file,
                names.join(", ")
            ));
        }
    }
    out
}

/// What the project's consoles leave out of materials: maps whose shade the
/// texture does not have either, and parallax.
fn console_map_notes(root: &Path, lib: &Library, manifest: &Manifest) -> Vec<String> {
    // (Without the list a project is made for the PC and both consoles. The
    // engine's own folder has no file, and ships nothing.)
    let Ok(ship) = crate::ship::Ship::load(root) else {
        return Vec::new();
    };
    let listed = &ship.platforms;
    let consoles = listed.is_empty() || listed.iter().any(|p| p == "n64" || p == "3ds");
    if !consoles || !crate::ship::path(root).is_file() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (logical, def) in &lib.materials {
        if def.parallax.is_some() {
            out.push(format!(
                "{logical}: the consoles draw its surface flat, without the parallax"
            ));
        }
        let maps = def.maps.iter().flat_map(|m| m.slots());
        if maps.filter(|(_, path)| !path.is_empty()).count() == 0 {
            continue;
        }
        let Some(name) = def
            .texture
            .as_deref()
            .map(|t| t.trim_start_matches("sprites/"))
        else {
            continue;
        };
        if manifest
            .sprites
            .get(name)
            .is_some_and(|s| s.bake_light.is_none())
        {
            out.push(format!(
                "{logical}: the consoles draw `sprites/{name}` without the material's \
                 maps: `bake_light` on [sprites.{name}] paints their shade in there"
            ));
        }
    }
    out
}

/// Draws whose maps nothing reads: the model is baked without texture
/// coordinates.
fn unread_maps(
    root: &Path,
    items: &[trino_scene::DrawItem],
    manifest: &Manifest,
    uvs: &mut HashMap<String, bool>,
    found: &mut FileProblems,
) {
    for item in items {
        if item.surface.is_none() && item.sets.iter().all(Option::is_none) {
            continue;
        }
        let levels = item.lod.iter().filter_map(|l| match &l.draw {
            trino_scene::LodDraw::Model(_, p) => Some(p),
            _ => None,
        });
        for path in item.model.iter().map(|(_, p)| p).chain(levels) {
            let name = path.strip_prefix("models/").unwrap_or(path);
            let Some(decl) = manifest.models.get(name).filter(|d| d.maps.is_empty()) else {
                continue;
            };
            let has = *uvs.entry(name.to_string()).or_insert_with(|| {
                let pc = Platform::Pc;
                let source = crate::resolve_source(&root.join("assets"), pc, &decl.file);
                // With its palette, as the bake has it: a palette model keeps
                // its UVs without a `texture`.
                let assets = root.join("assets");
                let memo = crate::palette::PaletteMemo::default();
                let opts = manifest.model_options(&assets, pc, name, decl, &memo);
                let blob = source
                    .ok()
                    .zip(opts.ok())
                    .and_then(|(s, o)| crate::bake_model(&s, &o).ok());
                let mesh = blob.as_deref().map(trino_core::Mesh::from_tmdl);
                // (A model that does not bake is the bake's to say.)
                mesh.is_none_or(|m| m.is_ok_and(|m| m.has_uvs()))
            });
            if !has {
                found.error(
                    Some(&item.owner),
                    format!(
                        "{}: its material's maps are not drawn on `{path}`, baked without \
                         texture coordinates: give [models.{name}] a `texture` (or `maps`)",
                        item.name
                    ),
                );
            }
        }
    }
}

/// A skinned model with `relief_edges` writes no march weights (`RLFW`, ADR
/// 0124 §6), so a material with `parallax` marches the displaced strip whole
/// and tears its edges.
fn skinned_relief_problems(
    root: &Path,
    items: &[trino_scene::DrawItem],
    manifest: &Manifest,
    skinned: &mut HashMap<String, bool>,
    found: &mut FileProblems,
) {
    let mut said = HashSet::new();
    for item in items {
        let Some((_, path)) = &item.model else {
            continue;
        };
        let marches = item
            .surface
            .iter()
            .chain(item.sets.iter().flatten())
            .any(|s| s.parallax.is_some());
        if !marches {
            continue;
        }
        let name = path.strip_prefix("models/").unwrap_or(path);
        let Some(decl) = manifest
            .models
            .get(name)
            .filter(|d| d.relief_edges.is_some())
        else {
            continue;
        };
        let has_skin = *skinned.entry(name.to_string()).or_insert_with(|| {
            let source = crate::resolve_source(&root.join("assets"), Platform::Pc, &decl.file);
            source
                .ok()
                .and_then(|s| {
                    crate::model::load_mesh_with(&s, &crate::ModelOptions::default()).ok()
                })
                .is_some_and(|m| m.skeleton.is_some())
        });
        if has_skin {
            let message = format!(
                "{}: `{path}` is skinned and has `relief_edges`: it carries no march weights and \
                 tears under a material with `parallax`; use a material without `parallax`",
                item.name
            );
            if said.insert((item.owner.clone(), message.clone())) {
                found.say(Level::Warning, Some(item.owner.clone()), message);
            }
        }
    }
}

/// What a palette model's bake says, once per model.
type PaletteModels = HashMap<String, Result<usize, String>>;

/// A surface palette (issue #367) between a model, its manifest and the
/// materials drawn over it: a palette material on a model without one or with
/// another one, and vertex entries the palette lacks.
fn palette_problems(
    root: &Path,
    items: &[trino_scene::DrawItem],
    manifest: &Manifest,
    baked: &mut PaletteModels,
    found: &mut FileProblems,
) {
    let mut said = HashSet::new();
    for item in items {
        let Some((_, path)) = &item.model else {
            continue;
        };
        let name = path.strip_prefix("models/").unwrap_or(path);
        let Some(decl) = manifest.models.get(name) else {
            continue;
        };
        let mut sets = item.surface.iter().chain(item.sets.iter().flatten());
        let material = sets.find_map(|s| s.palette.map(|p| p.id));
        let mut problems = Vec::new();
        match (&decl.palette, material) {
            (None, Some(_)) => problems.push((
                Level::Error,
                format!(
                    "a palette material, but [models.{name}] in assets/manifest.toml names no \
                     palette"
                ),
            )),
            (Some(of_model), Some(of_material))
                if of_material.0 != trino_core::asset_id(of_model) =>
            {
                problems.push((
                    Level::Error,
                    format!(
                        "its material names another palette than [models.{name}], which was \
                         baked with `{of_model}`"
                    ),
                ));
            }
            _ => {}
        }
        // (The warm-up plans a palette's march by a material that names
        // the palette.)
        let unnamed = (item.surface.iter().chain(item.sets.iter().flatten()))
            .any(|s| s.parallax.is_some() && s.palette.is_none());
        if decl.palette.is_some() && unnamed {
            problems.push((
                Level::Warning,
                format!(
                    "its material has a `parallax` and no `palette:`: on a palette model the \
                     pipeline is built in the frame that first draws it; name the palette of \
                     [models.{name}]"
                ),
            ));
        }
        if decl.palette.is_some() {
            let outcome = baked
                .entry(name.to_string())
                .or_insert_with(|| palette_model(root, manifest, name));
            match outcome {
                Err(e) => problems.push((Level::Error, format!("`{path}`: {e}"))),
                Ok(0) => {}
                Ok(n) => problems.push((
                    Level::Warning,
                    format!("`{path}`: {n} vertices have no surface value: they draw as index 0"),
                )),
            }
        }
        for (level, what) in problems {
            let message = format!("{}: {what}", item.name);
            if said.insert((item.owner.clone(), message.clone())) {
                found.say(level, Some(item.owner.clone()), message);
            }
        }
    }
}

/// `loosen` limits past what the kit's parts hide: applied cut, and said
/// (issue #370).
fn cut_limits(scene: &Scene, lib: &Library, found: &mut FileProblems) {
    let mut cuts: Vec<(Vec<usize>, String)> = Vec::new();
    each(
        &scene.entities,
        &mut Vec::new(),
        "",
        &mut |path, name, e| {
            if let Some(l) = trino_scene::kit::scene::loosen_cut(lib, e) {
                let message = format!(
                    "{name}: `loosen` cut to turn {}, offset {}, scale {}: more would part it \
                     from its neighbors",
                    l.turn, l.offset, l.scale
                );
                cuts.push((path.to_vec(), message));
            }
        },
    );
    for (path, message) in cuts {
        found.say(Level::Warning, Some(path), message);
    }
}

/// The foundations of placed kit parts that stand above the ground (issue
/// #370): the four corners of the footprint at the model's lowest point,
/// against the entities that are the ground. A scene with none has nothing to
/// stand on and nothing is said.
fn floating(lib: &Library, r: &Resolved, found: &mut FileProblems) {
    use trino_scene::kit::ground::{FLOAT, corners};
    use trino_scene::kit::scene::{ground_of, lowest_drawn};
    let mut ground = None;
    // (A part inside a prefab too: a house is a prefab of kit parts.)
    for (at, item) in r.items.iter().enumerate() {
        let Some(of) = item.art.as_ref().and_then(|a| a.kit.as_ref()) else {
            continue;
        };
        let Some(kit) = lib.kits.get(&of.kit) else {
            found.error(
                Some(&item.owner),
                format!("{}: unknown kit `{}`", item.name, of.kit),
            );
            continue;
        };
        let Some(part) = kit.part(&of.part) else {
            let message = format!("{}: kit `{}` has no part `{}`", item.name, of.kit, of.part);
            found.error(Some(&item.owner), message);
            continue;
        };
        if part.kind != "foundation" {
            continue;
        }
        let ground = ground.get_or_insert_with(|| ground_of(lib, &r.items));
        // (Nothing to float over; the other kit parts are still looked at.)
        if ground.is_empty() {
            continue;
        }
        let Some(low) = lowest_drawn(lib, &r.items, at) else {
            continue;
        };
        let half = [
            kit.footprint[0] * part.cells[0] as f32 * 0.5,
            kit.footprint[2] * part.cells[2] as f32 * 0.5,
        ];
        // The corner farthest above what is under it; one over nothing
        // floats by all there is.
        let mut worst: Option<(Option<f32>, [f32; 2])> = None;
        let standing = ground.standing();
        for mut c in corners(&item.matrix, half, 0.0) {
            c.y = low;
            let by = standing.height(c).map(|y| c.y - y);
            if by.is_some_and(|by| by <= FLOAT) {
                continue;
            }
            let worse = worst.is_none_or(|(w, _)| match (w, by) {
                (Some(w), Some(by)) => by > w,
                (Some(_), None) => true,
                (None, _) => false,
            });
            if worse {
                worst = Some((by, [c.x, c.z]));
            }
        }
        if let Some((by, [x, z])) = worst {
            let how = match by {
                Some(by) => format!("{by:.2} m above the ground"),
                None => "over no ground".to_string(),
            };
            let message = format!(
                "{}: the foundation floats, its corner at ({x:.1}, {z:.1}) is {how}",
                item.name
            );
            found.error(Some(&item.owner), message);
        }
    }
}

/// Bake the palette model `name` as the PC does; how many of its vertices have
/// no surface value.
fn palette_model(root: &Path, manifest: &Manifest, name: &str) -> Result<usize, String> {
    let assets = root.join("assets");
    let decl = manifest.models.get(name).ok_or("not in the manifest")?;
    let platform = crate::Platform::Pc;
    let source = crate::resolve_source(&assets, platform, &decl.file)?;
    let memo = crate::palette::PaletteMemo::default();
    let options = manifest.model_options(&assets, platform, name, decl, &memo)?;
    crate::model::bake_model(&source, &options)?;
    Ok(crate::model::surf_facts(&source, &options)?.none)
}

/// A project's own game bakes a scene the manifest does not list from its
/// entities alone (ADR 0129): said, so that nobody finds it out by eye.
fn unlisted_products(root: &Path, manifest: &Manifest, r: &Resolved, found: &mut FileProblems) {
    let made = |i: &trino_scene::DrawItem| {
        let art = i.art.as_ref();
        art.is_some_and(|a| a.decal.is_some() || a.foliage.is_some())
    };
    if !r.items.iter().any(made) {
        return;
    }
    let file = real_file(found.places.file);
    let mut listed = manifest.scenes.values();
    if listed.any(|d| real_file(&root.join(&d.file)) == file) {
        return;
    }
    let message = "has decals or plants, and the manifest does not list it: a project's own game \
        does not show them. List it under `[scenes]` in assets/manifest.toml (ADR 0129)";
    found.say(Level::Warning, None, message.to_string());
}

/// `keep_off` names of a scene's foliage rules (issue #374) that nothing in it
/// answers to: a warning. (Rules that don't load are the products' to say.)
fn plant_problems(root: &Path, lib: &Library, r: &Resolved, found: &mut FileProblems) {
    for item in &r.items {
        let Some(def) = item.art.as_ref().and_then(|a| a.foliage.as_ref()) else {
            continue;
        };
        let rules = trino_scene::foliage::rules_path(&def.rules)
            .and_then(|path| std::fs::read_to_string(root.join(path)).ok())
            .and_then(|text| trino_scene::foliage::FoliageRules::from_ron(&text).ok());
        let Some(rules) = rules else {
            continue;
        };
        for said in crate::products::foliage::unmatched_keep_off(&rules, r, lib) {
            let message = format!("{}: {said}", item.name);
            found.say(Level::Warning, Some(item.owner.clone()), message);
        }
    }
}

/// Models a platform draws that its manifest does not bake for it (the
/// draw would silently show nothing there). Returns the resolves that make products, for
/// [`product_problems`].
fn platform_problems(
    scene: &Scene,
    lib: &Library,
    manifest: &Manifest,
    targets: &[Target],
    found: &mut FileProblems,
) -> Vec<(Target, Resolved)> {
    let mut said: HashSet<(Vec<usize>, String)> = HashSet::new();
    // (target, entity, model) already reported: a tier drawing what its
    // console draws is that console's problem, reported once.
    let mut missing: HashSet<(Target, Vec<usize>, String, String)> = HashSet::new();
    let mut made = Vec::new();
    // The hardware tiers too: an `n64_expanded` variant may draw a model
    // only that tier has (issue #54).
    for &target in targets {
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
        if crate::products::wanted(&r) {
            made.push((target, r));
        }
    }
    made
}

/// What a scene's products (issue #381) refuse, on each platform that makes
/// some, from that platform's own meshes, baked here from the masters (no
/// baked folder to be missing or stale).
fn product_problems(
    root: &Path,
    manifest: &Arc<Manifest>,
    meshes: &mut BTreeMap<&'static str, SourceMeshes>,
    made: Vec<(Target, Resolved)>,
    lib: &Library,
    found: &mut FileProblems,
) {
    use crate::products::{self, Request, Stages};
    let path = found.places.file;
    let file = path.strip_prefix(root).unwrap_or(path);
    let file = file.to_string_lossy().into_owned();
    let assets = root.join("assets");
    let mut said = HashSet::new();
    // The consoles that hold painted copies of models.
    let mut painted = Vec::new();
    for (target, resolved) in made {
        let meshes = meshes
            .entry(Platform::of(target).key())
            .or_insert_with(|| SourceMeshes::new(&assets, target, manifest.clone()))
            .of(target);
        let req = Request {
            scene: products::scene_name(manifest, &file),
            target,
            lib,
            manifest,
            meshes: &meshes,
            stages: Stages::ALL,
            cancel: None,
        };
        let made = products::generate(&resolved, &req);
        if made.models.iter().any(|m| m.kind == products::Kind::Paint) {
            painted.push(target);
        }
        let refused = made.problems.into_iter().map(|p| (Level::Error, p));
        let warned = made.warnings.into_iter().map(|p| (Level::Warning, p));
        for (level, p) in refused.chain(warned) {
            if said.insert((p.owner.clone(), p.message.clone())) {
                let at = (!p.owner.is_empty()).then(|| p.owner.clone());
                found.say(level, at, format!("[{}] {}", target.key(), p.message));
            }
        }
    }
    // A copy per painted instance is RAM (issue #372): past the tier's
    // budget the scene fails here, as it would at load.
    let groups = crate::groups::scene_groups(found.scene);
    let groups: Vec<&str> = groups.iter().map(String::as_str).collect();
    for target in painted {
        let platform = Platform::of(target);
        // (A scene that does not bake is said by what refuses it.)
        let Ok((plan, _)) = crate::memory::plan_of_the_rest(&assets, platform, target.hw_tier())
        else {
            continue;
        };
        if let Err(why) = plan.check(&groups) {
            found.error(
                None,
                format!("[{}] with its painted copies: {why}", target.key()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two problems are one when they are at one place, whatever their text; and
    /// two that are the same in everything are two.
    #[test]
    fn what_is_seen_again_is_the_same_one_at_the_same_place() {
        let at = |entity: usize| Problem {
            level: Level::Error,
            file: Some("scenes/part.scene.ron".into()),
            entity: Some(vec![entity]),
            name: "rock".into(),
            message: "rock: wrong".into(),
            resolved: false,
            across: None,
            levels: vec!["scenes/bay.scene.ron".into()],
            shared: true,
        };
        let pairs = |old: &[Problem], new: &[Problem]| {
            let old = old.iter().enumerate().map(|(i, p)| (i, p.same()));
            seen_again(old, new.iter().map(Problem::same))
        };
        let both = [at(0), at(1)];
        assert_eq!(pairs(&both, &[at(1)]), [Some(1)]);
        assert_eq!(pairs(&both, &[at(2), at(0)]), [None, Some(0)]);
        let twice = [at(0), at(0)];
        assert_eq!(pairs(&twice, &twice), [Some(0), Some(1)]);
        assert_eq!(pairs(&both, &twice), [Some(0), None]);
        // In whichever levels each was seen.
        let mut lake = at(1);
        lake.levels = vec!["scenes/lake.scene.ron".into()];
        assert_eq!(pairs(&both, &[lake]), [Some(1)]);
    }
}
