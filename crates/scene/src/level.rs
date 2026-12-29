//! A level in several files (issue #337, ADR 0105): a scene that lists others,
//! its **parts**, edited, baked and played together as if they were one file.
//!
//! ```ron
//! // scenes/valley.scene.ron
//! (version: 17, name: "valley", parts: ["valley/north", "valley/river"], entities: [ .. ])
//! ```
//!
//! A part is `<the level's folder>/<name>.scene.ron`: a scene like any other.
//! In the level it gives its entities, after the level's own and in the order
//! of the list, and the groups it `requires`; its environment is its own, for
//! when it is opened alone. [`Scene::load`] joins them, so everything that
//! reads a scene file reads the level.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::listed::Listed;
use crate::{Entity, Scene};

const EXTENSION: &str = ".scene.ron";

/// A level as its files are: what an editor holds.
#[derive(Clone, Debug)]
pub struct Level {
    /// Every file's entities. [`Entity::part`] of a root says whose it is;
    /// the rest is the level's own.
    pub scene: Scene,
    /// In the order of [`Scene::parts`].
    pub parts: Vec<Part>,
}

/// One of a level's parts.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub file: PathBuf,
    /// The file's text as it was read.
    pub text: String,
    /// What the file says besides its entities.
    pub own: Scene,
    /// Why it is not in the level: it cannot be read, or is no part.
    pub broken: Option<String>,
}

/// The file at `path` as the disk has it: a link, or a name in another case
/// where the disk makes no difference, is one file under two names. One that is
/// not there is in its folder as the disk has that.
pub fn real_file(path: &Path) -> PathBuf {
    let real = |p: &Path| match p.as_os_str().is_empty() {
        true => std::fs::canonicalize("."),
        false => std::fs::canonicalize(p),
    };
    let in_folder = || Some(real(path.parent()?).ok()?.join(path.file_name()?));
    let there = real(path).ok().or_else(in_folder);
    there.unwrap_or_else(|| crate::library::clean(path))
}

impl Part {
    /// What is wrong with the file itself, when that is why it is broken: its
    /// text is no scene. Any other reason is about the list it is in.
    pub fn own_problem(&self) -> Option<&str> {
        let why = self.broken.as_deref()?;
        let at = format!("`: {}: ", self.file.display());
        why.split_once(&at).map(|(_, why)| why)
    }

    /// Does the file list parts of its own? Then it is a level, and in no other.
    pub fn is_level(&self) -> bool {
        self.broken.is_some() && Scene::from_ron(&self.text).is_ok_and(|own| !own.parts.is_empty())
    }

    /// The text of this part, the `i`-th (from 0) of the level `scene`, when
    /// it is not the one its file has any more: only the edited files of a
    /// level are written. A broken part's never is.
    pub fn new_text(&self, scene: &Scene, i: usize) -> Option<String> {
        if self.broken.is_some() {
            return None;
        }
        let now = part_scene(scene, &self.own, i);
        let same = Scene::from_ron(&self.text).is_ok_and(|was| was == now);
        (!same).then(|| now.to_ron_over(&self.text))
    }
}

/// Part `i` (from 0) of those the level at `level` lists, from its file, and
/// its entities, marked as its own. A broken one has none.
pub fn read_part(level: &Path, names: &[String], i: usize) -> (Part, Vec<Entity>) {
    let real = |name: &str| real_file(&part_file(level, name));
    let name = &names[i];
    let file = real(name);
    let before = names[..i].iter().filter(|n| part_name_problem(n).is_none());
    let twice = before.into_iter().any(|n| real(n) == file);
    let refused = refusal(name, &file, &real_file(level), i, twice);
    read_from(level, name, i, refused)
}

/// Why the file of part `i`, called `name`, is not even read: `file` is where
/// it really is, `own` where the level's is, `twice` whether another part has
/// it.
fn refusal(name: &str, file: &Path, own: &Path, i: usize, twice: bool) -> Option<String> {
    part_name_problem(name).or_else(|| {
        if file == own {
            Some("a level is not a part of itself".into())
        } else if i >= u16::MAX as usize {
            Some("too many parts".into())
        } else {
            twice.then(|| "it is in the list twice".into())
        }
    })
}

/// Part `i` of the level at `level`, called `name`, or why it is `refused`
/// before its file is read.
fn read_from(level: &Path, name: &str, i: usize, refused: Option<String>) -> (Part, Vec<Entity>) {
    let file = part_file(level, name);
    let mut part = Part {
        text: String::new(),
        own: Scene::new(name.rsplit('/').next().unwrap_or(name)),
        broken: None,
        file,
    };
    let scene = || {
        if let Some(why) = refused {
            return Err(why);
        }
        let named = |e: String| format!("{}: {e}", part.file.display());
        part.text = std::fs::read_to_string(&part.file).map_err(|e| match e.kind() {
            // (It is there and no text: its own mistake, like the next.)
            std::io::ErrorKind::InvalidData => named(format!("cannot read: {e}")),
            _ => cannot_read(&part.file, e),
        })?;
        let scene = Scene::from_ron(&part.text).map_err(named)?;
        if !scene.parts.is_empty() {
            return Err(format!(
                "{} has parts of its own: a level is one list of files",
                part.file.display()
            ));
        }
        Ok(scene)
    };
    match scene() {
        Ok(mut scene) => {
            let mut entities = std::mem::take(&mut scene.entities);
            entities.iter_mut().for_each(|e| e.part = i as u16 + 1);
            part.own = scene;
            (part, entities)
        }
        Err(why) => {
            part.broken = Some(format!("part `{name}`: {why}"));
            (part, Vec::new())
        }
    }
}

/// The text of a level's own file, when it is not what `text`, the one it
/// has, says any more.
pub fn own_text(scene: &Scene, text: &str) -> Option<String> {
    let now = scene.own();
    let same = Scene::from_ron(text).is_ok_and(|was| was == *now);
    (!same).then(|| now.to_ron_over(text))
}

/// Where a part named `part` is, for the level at `level`.
pub fn part_file(level: &Path, part: &str) -> PathBuf {
    let folder = level.parent().unwrap_or(Path::new(""));
    folder.join(format!("{part}{EXTENSION}"))
}

/// Why `part` is no name of a part, if it is not: a path below the level's
/// folder, with `/` on every system and no extension.
pub fn part_name_problem(part: &str) -> Option<String> {
    if part.ends_with(EXTENSION) {
        let name = part.trim_end_matches(EXTENSION);
        return Some(format!("write it without the extension, \"{name}\""));
    }
    let plain = |c| matches!(c, Component::Normal(_));
    let below = !part.contains('\\')
        && part.split('/').all(|c| !c.is_empty() && c != ".")
        && Path::new(part).components().all(plain);
    (!below).then(|| {
        "a part is a file in the level's folder or below it: \"north\", \"valley/north\"".into()
    })
}

impl Level {
    /// The level at `path`, a scene with no parts too. A part that is missing
    /// or broken is an error.
    pub fn load(path: &Path) -> Result<Level, String> {
        let named = |e: String| format!("{}: {e}", path.display());
        let level = Level::open(path, &read(path)?).map_err(named)?;
        match level.parts.iter().find_map(|p| p.broken.clone()) {
            Some(e) => Err(named(e)),
            None => Ok(level),
        }
    }

    /// The level whose own file is `path`, with `text`, its parts from disk.
    /// A broken part is there, without entities, saying why.
    pub fn open(path: &Path, text: &str) -> Result<Level, String> {
        let scene = Scene::from_ron(text)?;
        let mut level = Level {
            parts: Vec::new(),
            scene,
        };
        let own = real_file(path);
        let mut seen = BTreeSet::new();
        for i in 0..level.scene.parts.len() {
            let name = &level.scene.parts[i];
            let file = real_file(&part_file(path, name));
            let refused = refusal(name, &file, &own, i, seen.contains(&file));
            if refused.is_none() {
                seen.insert(file);
            }
            let (part, entities) = read_from(path, name, i, refused);
            level.scene.entities.extend(entities);
            level.parts.push(part);
        }
        Ok(level)
    }

    /// Every file of the level, its own first.
    pub fn files(&self, path: &Path) -> Vec<PathBuf> {
        let parts = self.parts.iter().map(|p| p.file.clone());
        std::iter::once(path.to_path_buf()).chain(parts).collect()
    }

    /// What part `i` (from 0) has as a scene of its own: what its file says.
    pub fn part(&self, i: usize) -> Scene {
        part_scene(&self.scene, &self.parts[i].own, i)
    }

    /// The level as one file would say it.
    pub fn flat(mut self) -> Scene {
        for part in &self.parts {
            for group in &part.own.requires {
                if !self.scene.requires.contains(group) {
                    self.scene.requires.push(group.clone());
                }
            }
        }
        let mut scene = self.scene;
        // (An editor may have moved a root to another file.)
        scene.entities.sort_by_key(|e| e.part);
        scene.entities.iter_mut().for_each(clear);
        scene.parts.clear();
        scene
    }
}

/// The scene file of part `i` (from 0) of the level `scene`: `own`, which is
/// what the file says besides its entities, with the roots that are in it.
pub fn part_scene(scene: &Scene, own: &Scene, i: usize) -> Scene {
    let mut out = own.clone();
    out.entities = roots(scene, i as u16 + 1);
    out
}

/// The file of each of the level's roots and its index in it: 0 is the
/// level's own file, `i` its part `i - 1`.
pub fn places(scene: &Scene) -> Vec<(usize, usize)> {
    let last = scene.entities.iter().map(|e| e.part).max().unwrap_or(0);
    let mut next = vec![0; usize::from(last) + 1];
    let place = |e: &Entity| {
        let at = &mut next[usize::from(e.part)];
        *at += 1;
        (e.part.into(), *at - 1)
    };
    scene.entities.iter().map(place).collect()
}

/// The roots of file `part`, as the file says them.
pub(crate) fn roots(scene: &Scene, part: u16) -> Vec<Entity> {
    let mut out: Vec<Entity> = scene
        .entities
        .iter()
        .filter(|e| e.part == part)
        .cloned()
        .collect();
    out.iter_mut().for_each(clear);
    out
}

/// Forget whose `e` and what is below it are.
pub fn clear(e: &mut Entity) {
    e.part = 0;
    e.children.iter_mut().for_each(clear);
}

/// Does `e` or anything below it say whose it is?
pub(crate) fn marked(e: &Entity) -> bool {
    e.part != 0 || e.children.iter().any(marked)
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| cannot_read(path, e))
}

fn cannot_read(path: &Path, e: std::io::Error) -> String {
    format!("cannot read {}: {e}", path.display())
}

/// The names the scene file `text` lists as its parts. A level with a mistake in
/// its text is no scene and has its parts still; none when the mistake is in the
/// list, which leaves its names in doubt: [`parts_of`] looks for their files.
pub fn listed_parts(text: &str) -> Vec<String> {
    match listed(text) {
        Listed::Names(names) => names,
        Listed::Maybe(_) => Vec::new(),
    }
}

fn listed(text: &str) -> Listed {
    // (Most scenes are no level, and reading a large one is slow.)
    if !text.contains("parts") {
        return Listed::Names(Vec::new());
    }
    match Scene::from_ron(text) {
        Ok(scene) => Listed::Names(scene.parts),
        Err(_) => Listed::of(text),
    }
}

/// The parts each of `files` lists, by file; the ones that list none, or
/// cannot be read, are left out. One that is read and is no scene, for a
/// mistake in it, is there: what it lists is in it still. When the mistake is in
/// the list itself, its parts are the files that it may name.
pub fn parts_of(files: &[PathBuf]) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let named = |file: &PathBuf, names: &[String]| -> Vec<PathBuf> {
        let names = names.iter().filter(|p| part_name_problem(p).is_none());
        names.map(|p| part_file(file, p)).collect()
    };
    let listed = |file: &PathBuf| {
        let text = std::fs::read(file).ok()?;
        let (level, parts) = match listed(&String::from_utf8_lossy(&text)) {
            Listed::Names(names) => (!names.is_empty(), named(file, &names)),
            Listed::Maybe(names) => {
                let mut parts = named(file, &names);
                parts.retain(|p| p != file && p.is_file());
                (!parts.is_empty(), parts)
            }
        };
        level.then(|| (file.clone(), parts))
    };
    files.iter().filter_map(listed).collect()
}

/// What tells the scene at `path` from another: its file and its parts', as the
/// disk has them ([`real_file`]). A link beside a level is that level, and one in
/// another folder has the parts that are there.
pub fn real_files(path: &Path) -> Vec<PathBuf> {
    let own = path.to_path_buf();
    let levels = parts_of(std::slice::from_ref(&own));
    let parts = levels.into_iter().flat_map(|(_, parts)| parts);
    let files = std::iter::once(own).chain(parts);
    files.map(|f| real_file(&f)).collect()
}

/// `files` without the ones another of them has as a part, under whatever name
/// ([`real_file`]): what a tool goes through to see each entity of a project
/// once, where it is. One with parts of its own stays: it is in no level,
/// whatever lists it, and what is in its parts is seen nowhere else.
pub fn without_parts(mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    let levels = parts_of(&files);
    let parts = levels.iter().flat_map(|(_, parts)| parts);
    let mut parts: BTreeSet<PathBuf> = parts.map(|p| real_file(p)).collect();
    for (level, _) in &levels {
        parts.remove(&real_file(level));
    }
    // (Most projects have no level.)
    files.retain(|f| parts.is_empty() || !parts.contains(&real_file(f)));
    files
}
