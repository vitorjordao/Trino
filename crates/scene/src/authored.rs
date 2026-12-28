//! A scene as it was authored, for a project's own bake (issue #327).
//!
//! [`crate::resolve`] flattens a scene into what is drawn: world matrices,
//! and nothing of an entity that is hidden. [`authored`] keeps what the file
//! says instead: **every** entity, hidden ones and what is under them too,
//! with its parent and its own `transform` (the exact position, rotation and
//! scale, `quat` bit for bit), and every prefab instance replaced by its parts with
//! the instance's overrides applied.
//!
//! ```
//! # use trino_scene::{Library, Scene, authored};
//! # let text = "(version: 11, name: \"s\", entities: [(name: \"a\", visible: false)])";
//! let scene = Scene::from_ron(text).unwrap();
//! let all = authored(&scene, &Library::default());
//! for e in &all.entities {
//!     let t = &e.entity.transform;
//!     // `quat` has the file's bits; `t.rotation()` is the same turn scaled to
//!     // length 1, and the angles' when there is no `quat`.
//!     let q = t.quat.unwrap_or_else(|| {
//!         let q = t.rotation();
//!         [q.x, q.y, q.z, q.w]
//!     });
//!     let _ = (&e.name, e.parent, e.entity.visible, t.pos, q, t.scale);
//!     for block in e.entity.blocks() {
//!         let _ = (&block.kind, block.enabled, &block.fields);
//!     }
//! }
//! assert!(all.problems.is_empty());
//! ```
//!
//! What an `Entity("./x")` of a block points at is [`Authored::target`], and a
//! `Block((entity: "./x", nth: 1))` [`Authored::target_block`]. Enumerations
//! and flags are the names of the file; the project's schema
//! ([`Library::props_schema`]) has their order.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::prefab::added_in;
use crate::resolve::MAX_PREFAB_DEPTH;
use crate::{Entity, Library, Scene};

/// One entity of a scene or part of a prefab instance.
#[derive(Clone, Debug)]
pub struct AuthoredEntity<'a> {
    /// Its name path from the scene root, as [`crate::DrawItem::name`] has
    /// it: a prefab's parts go on from the instance (`lamp-1/lamp/bulb`).
    pub name: String,
    /// What it hangs from, an index of [`Authored::entities`]: always before
    /// it. A prefab's root hangs from the instance.
    pub parent: Option<usize>,
    /// The root of the innermost prefab instance it is a part of: what `./x`
    /// is relative to in its references.
    pub prefab_root: Option<usize>,
    /// The scene entity it comes from, as an index path ([`Scene::get`]): its
    /// own, or the instance's.
    pub owner: Vec<usize>,
    /// Are it and everything above it visible? ([`Entity::visible`] is its
    /// own flag.)
    pub shown: bool,
    /// The entity, with the instance's overrides. What is under it are
    /// entries of their own: go by `parent`, not by its `children`.
    pub entity: Cow<'a, Entity>,
}

/// What [`authored`] returns.
#[derive(Clone, Debug, Default)]
pub struct Authored<'a> {
    /// Depth first, in the order of the file; an instance's parts come before
    /// its own children. Leaving out what is hidden, the order of
    /// [`crate::Resolved::items`].
    pub entities: Vec<AuthoredEntity<'a>>,
    /// Instances that could not be expanded (an unknown prefab, a cycle),
    /// overrides of parts that are gone, and of blocks or keys a part does
    /// not have ([`crate::Override::props_problems`]): what [`crate::resolve`]
    /// says, in its words, of hidden entities too.
    pub problems: Vec<String>,
    /// Of each problem, the scene's own entity it is about.
    owners: Vec<Vec<usize>>,
    /// Name path -> entities.
    names: HashMap<String, Vec<usize>>,
}

impl Authored<'_> {
    /// The entity problem `i` is about: its index path in the scene, `None`
    /// for one that is of a prefab's own file.
    pub fn owner_of(&self, i: usize) -> Option<&[usize]> {
        let owner = self.owners.get(i).map(Vec::as_slice);
        owner.filter(|p| !p.is_empty())
    }

    fn problem(&mut self, owner: &[usize], message: String) {
        self.problems.push(message);
        self.owners.push(owner.to_vec());
    }

    /// The entity a reference in a block of entity `from` names, by the rules
    /// of the bake ([`crate::props`]), except that a hidden entity can be
    /// pointed at: `Ok(None)` for `""`, and why not for one that names none or
    /// several.
    pub fn target(&self, from: usize, reference: &str) -> Result<Option<usize>, String> {
        if reference.is_empty() {
            return Ok(None);
        }
        let root = self.entities[from].prefab_root;
        let scope = root.map(|r| self.entities[r].name.as_str());
        let name = crate::resolve::absolute_ref(scope, reference)?;
        match self.names.get(&name).map_or(&[][..], |v| v) {
            [] => Err(format!("`{name}`, which is not in the scene")),
            [one] => Ok(Some(*one)),
            many => Err(format!(
                "`{name}`, but {} entities have that name",
                many.len()
            )),
        }
    }

    /// The block a `Block` of entity `from` points at, `kind` being the one its
    /// schema names ([`crate::schema::FieldSchema::block`]): the entity, and
    /// the place of the block among [`Entity::blocks`]. `Ok(None)` when it is
    /// unset.
    pub fn target_block(
        &self,
        from: usize,
        kind: &str,
        to: &crate::BlockRef,
    ) -> Result<Option<(usize, usize)>, String> {
        let Some(at) = self.target(from, &to.entity)? else {
            return Ok(None);
        };
        let mut blocks = crate::props::numbered(self.entities[at].entity.blocks());
        let place = blocks.position(|(nth, p)| nth == to.nth && p.kind == kind);
        let label = || crate::props::block_label(kind, to.nth);
        let missing = || format!("`{}`, which has no block `{}`", to.entity, label());
        Ok(Some((at, place.ok_or_else(missing)?)))
    }
}

/// Every entity of `scene` as the file has it: see the module's docs.
/// Platform variants are not applied; they are in the entity (`platforms`).
pub fn authored<'a>(scene: &'a Scene, lib: &Library) -> Authored<'a> {
    let mut w = Walk {
        lib,
        out: Authored::default(),
        stack: Vec::new(),
        added: HashMap::new(),
    };
    for (i, e) in scene.entities.iter().enumerate() {
        w.scene_entity(e, None, &mut vec![i]);
    }
    let mut out = w.out;
    for (i, e) in out.entities.iter().enumerate() {
        out.names.entry(e.name.clone()).or_default().push(i);
    }
    out
}

struct Walk<'a, 'l> {
    lib: &'l Library,
    out: Authored<'a>,
    /// The prefabs being expanded.
    stack: Vec<String>,
    /// What the instances being expanded add, with how many of those prefabs
    /// are around the file it is written in.
    added: HashMap<*const Entity, usize>,
}

impl<'a> Walk<'a, '_> {
    fn push(
        &mut self,
        entity: Cow<'a, Entity>,
        parent: Option<usize>,
        prefab_root: Option<usize>,
        owner: &[usize],
    ) -> usize {
        let up = parent.map(|p| &self.out.entities[p]);
        let name = match up {
            Some(p) => format!("{}/{}", p.name, entity.name),
            None => entity.name.clone(),
        };
        let shown = entity.visible && up.is_none_or(|p| p.shown);
        self.out.entities.push(AuthoredEntity {
            name,
            parent,
            prefab_root,
            owner: owner.to_vec(),
            shown,
            entity,
        });
        self.out.entities.len() - 1
    }

    fn scene_entity(&mut self, e: &'a Entity, parent: Option<usize>, at: &mut Vec<usize>) {
        let here = self.push(Cow::Borrowed(e), parent, None, at);
        self.instance(here, at);
        for (i, c) in e.children.iter().enumerate() {
            at.push(i);
            self.scene_entity(c, Some(here), at);
            at.pop();
        }
    }

    /// The parts of the prefab that the entity `here` instances, if any.
    fn instance(&mut self, here: usize, owner: &[usize]) {
        let Some(inst) = self.out.entities[here].entity.prefab.clone() else {
            return;
        };
        let name = &self.out.entities[here].name;
        if self.stack.contains(&inst.path) || self.stack.len() >= MAX_PREFAB_DEPTH {
            let message = format!(
                "{name}: prefab cycle through `{}` ({}) — instance skipped",
                inst.path,
                self.stack.join(" → ")
            );
            return self.out.problem(owner, message);
        }
        match self.lib.expand(&inst) {
            Ok((root, stale)) => {
                let gone = stale
                    .iter()
                    .map(|s| format!("{name}: override target `{s}` not found in `{}`", inst.path));
                let (said, props) = self.lib.instance_problems(&inst);
                let said = said.into_iter().chain(props);
                let said = said.map(|p| format!("{name}: {p}"));
                let own: Vec<String> = gone.chain(said).collect();
                for p in own {
                    self.out.problem(owner, p);
                }
                let (said, props) = self.lib.variant_problems(&inst.path);
                for p in said.into_iter().chain(props) {
                    if !self.out.problems.contains(&p) {
                        self.out.problem(&[], p);
                    }
                }
                let prefab = &self.lib.prefabs[&inst.path].root;
                let added = added_in(prefab, &inst.overrides, &root);
                let file = self.stack.len();
                self.added.extend(added.iter().map(|e| (*e, file)));
                self.stack.push(inst.path);
                self.part(root, here, None, owner);
                self.stack.pop();
                self.added.retain(|e, _| !added.contains(e));
            }
            Err(e) => {
                let message = format!("{name}: {e}");
                self.out.problem(owner, message);
            }
        }
    }

    fn part(&mut self, mut e: Entity, parent: usize, root: Option<usize>, owner: &[usize]) {
        let children = std::mem::take(&mut e.children);
        let root = root.unwrap_or(self.out.entities.len());
        let here = self.push(Cow::Owned(e), Some(parent), Some(root), owner);
        self.instance(here, owner);
        // (By where they are before they move: what an instance adds is of the
        // file that has the instance.)
        let file = |c| self.added.get(&std::ptr::from_ref(c)).copied();
        let files: Vec<Option<usize>> = children.iter().map(file).collect();
        for (c, file) in children.into_iter().zip(files) {
            let around = file.map(|at| self.stack.split_off(at));
            self.part(c, here, Some(root), owner);
            self.stack.extend(around.into_iter().flatten());
        }
    }
}
