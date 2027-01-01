//! Entities taken from one place of a scene to another (issue #333, ADR 0110):
//! copied as text and pasted, duplicated, or moved under another parent at a
//! place among its children.
//!
//! What refers to an entity names it by its path (ADR 0053), and a copy has
//! another one. Among entities copied together a reference is to the copy; one
//! to anything else stays as it was written. So the text of a copy says, in a
//! comment on its first line, how references named what was copied:
//!
//! ```text
//! // trino copy from ["gameplay/exit"]
//! (name: "exit", ..)
//! ```
//!
//! One entity is written alone and several as a list. A text without the line,
//! written by hand or by another program, is read as if it came from the root
//! of a scene.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::prefab::Around;
use crate::resolve::name_matches;
use crate::{Entity, Library, PrefabInstance, Scene, Target, Variant, VisComponent, splice};

/// What the first line of a copy starts with.
const HEAD: &str = "// trino copy from ";

/// How the references of a document name its entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refs {
    /// By the path of names from the scene's root: `a/b`.
    Scene,
    /// From the prefab's root, the document's only one: `.` and `./b`.
    Prefab,
}

impl Refs {
    /// How a reference names the entity at `path`.
    pub fn name(self, scene: &Scene, path: &[usize]) -> Option<String> {
        let mut names = Vec::new();
        for i in 1..=path.len() {
            names.push(scene.get(&path[..i])?.name.as_str());
        }
        Some(match self {
            Refs::Scene => names.join("/"),
            Refs::Prefab => {
                names[0] = ".";
                names.join("/")
            }
        })
    }

    /// How it names `name` under what it names `parent` (`None`: a root).
    fn below(self, parent: Option<&str>, name: &str) -> String {
        match (self, parent) {
            (_, Some(p)) => format!("{p}/{name}"),
            (Refs::Scene, None) => name.into(),
            (Refs::Prefab, None) => ".".into(),
        }
    }
}

/// Entities copied together, each with what is under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub entities: Vec<Entity>,
    /// How a reference named each where it was copied.
    pub from: Vec<String>,
}

impl Clip {
    /// The entities at `paths` in the order of the tree; one under another is
    /// copied with it, once.
    pub fn of(scene: &Scene, paths: &[Vec<usize>], refs: Refs, lib: &Library) -> Clip {
        let mut top = top_level(paths);
        top.retain(|p| scene.get(p).is_some());
        let each = top
            .iter()
            .filter_map(|p| Some((scene.get(p)?.clone(), refs.name(scene, p)?)));
        let (mut entities, from): (Vec<Entity>, _) = each.unzip();
        // (A copy is in no file of a level yet, as its text says.)
        entities.iter_mut().for_each(|e| e.part = 0);
        let mut clip = Clip { entities, from };
        clip.say_which_rooms(scene, &top, refs, lib);
        clip
    }

    /// A portal names a cell by the end of its path, and means the first of the
    /// document that ends so. Copied with that cell, it gets the whole path the
    /// copy knows it by. When it means another, but its name would fit a copied
    /// one as well, it gets the whole path of that other after a `/`.
    fn say_which_rooms(&mut self, scene: &Scene, top: &[Vec<usize>], refs: Refs, lib: &Library) {
        if !has_portals(&self.entities) {
            return;
        }
        let rooms = Room::all(&scene.entities, lib);
        let copied = |r: &Room| top.iter().find(|p| r.at.starts_with(p));
        let root = match (refs, &scene.entities[..]) {
            (Refs::Prefab, [root, ..]) => format!("{}/", root.name),
            _ => String::new(),
        };
        each_outward_portal(&mut self.entities, lib, &mut |name| {
            let mut all = rooms.iter().filter(|r| name_matches(&r.name, name));
            let Some(meant) = all.next() else { return };
            match copied(meant) {
                // (Copied from a prefab without its root, it goes without it.)
                Some(at) if at.len() > 1 => {
                    let whole = &meant.name;
                    *name = whole.strip_prefix(&root).unwrap_or(whole).into();
                }
                Some(_) => *name = meant.name.clone(),
                None if all.any(|r| copied(r).is_some()) => *name = format!("/{}", meant.name),
                None => (),
            }
        });
    }

    pub fn to_ron(&self) -> String {
        let from = ron::to_string(&self.from).expect("names are text");
        let body = match &self.entities[..] {
            [e] => ron::ser::to_string_pretty(e, crate::pretty_config()),
            all => ron::ser::to_string_pretty(all, crate::pretty_config()),
        };
        let body = body.expect("serialization cannot fail");
        format!("{HEAD}{from}\n{body}")
    }

    /// Read what [`to_ron`](Self::to_ron) writes, and what a person or a
    /// program would: an entity, a list of them, or several with commas and no
    /// brackets. What is not of an entity is an error, not left out: the text of
    /// a whole scene, or a component of a newer version.
    pub fn from_ron(text: &str) -> Result<Clip, String> {
        let text = text.trim_start_matches('\u{feff}').trim();
        let head = text.lines().next().and_then(|l| l.strip_prefix(HEAD));
        let from: Option<Vec<String>> = head.and_then(|h| ron::from_str(h.trim()).ok());
        let bare = format!("[{text}\n]");
        // (Neither reads what is no RON; `ron` says why below.)
        let fields = splice::fields(text, "children").or_else(|| splice::fields(&bare, "children"));
        let fields = fields.unwrap_or_default();
        for (field, whole) in [("entities", "scene"), ("root", "prefab")] {
            if fields.iter().any(|f| f == field) {
                return Err(format!(
                    "the text of a whole {whole}, not of entities: open it and copy what is in it"
                ));
            }
        }
        let one = ron::from_str::<Entity>(text).map(|e| vec![e]);
        let entities = one.or_else(|alone| {
            let list = ron::from_str::<Vec<Entity>>(text);
            let list = list.or_else(|_| ron::from_str::<Vec<Entity>>(&bare));
            list.map_err(|_| alone.to_string())
        })?;
        if entities.is_empty() {
            return Err("an empty list".into());
        }
        let known = fields_of::<Entity>();
        if let Some(field) = fields.iter().find(|f| !known.contains(&f.as_str())) {
            return Err(format!(
                "`{field}` is nothing an entity has here (is it of a newer version?)"
            ));
        }
        let from = from.filter(|f| f.len() == entities.len());
        let from = from.unwrap_or_else(|| entities.iter().map(|e| e.name.clone()).collect());
        Ok(Clip { entities, from })
    }

    /// Put them under `parent` (`None`: at the root), before its child number
    /// `at`, or after the last. A name the scene has already gets a number, and
    /// references among them follow. At the root they go in the level's own
    /// file, or in the one that [`Entity::part`] was given meanwhile. Returns
    /// their paths; `None` with no parent there.
    pub fn paste(
        mut self,
        scene: &mut Scene,
        parent: Option<&[usize]>,
        at: usize,
        refs: Refs,
        lib: &Library,
    ) -> Option<Vec<Vec<usize>>> {
        let above = match parent {
            Some(p) => Some(refs.name(scene, p)?),
            None => None,
        };
        let above = vec![above; self.entities.len()];
        self.settle(scene, &above, refs, lib);
        put(scene, parent, at, self.entities)
    }

    /// Give each a name `scene` does not have, and make what refers to them
    /// among themselves refer to them where they will be: under what a reference
    /// there names `above`, each its own.
    fn settle(&mut self, scene: &Scene, above: &[Option<String>], refs: Refs, lib: &Library) {
        let mut names = Names::of(scene);
        let rooms = Room::all(&self.entities, lib);
        if !rooms.is_empty() {
            // A portal finds a cell by the end of its path, in an instance too:
            // no other cell's path has the new name in it.
            for r in Room::all(&scene.entities, lib) {
                names.taken.extend(r.name.split('/').map(String::from));
            }
            // (Nor in one that is copied, but none loses its name to that.)
            let own: HashSet<&str> = self.entities.iter().map(|e| e.name.as_str()).collect();
            let inside = rooms.iter().flat_map(|r| r.name.split('/').skip(1));
            let inside = inside.filter(|name| !own.contains(name));
            names.taken.extend(inside.map(String::from));
            // (But for the cells of an instance that adds portals: such a
            // portal would take its own for one of that name beside it.)
            each_held(&self.entities, &mut |e| {
                let own = own_cells(e, lib).into_iter();
                let last = own.filter_map(|r| r.name.rsplit('/').next().map(String::from));
                names.taken.extend(last);
            });
        }
        // Where each cell was and will be; the names are still the old ones.
        let was = |r: &Room| {
            let i = r.at[0];
            let name = &self.entities[i].name;
            plain(&self.from[i], name) + &r.name[name.len()..]
        };
        let was: Vec<String> = rooms.iter().map(was).collect();
        let old: Vec<usize> = self.entities.iter().map(|e| e.name.len()).collect();
        let mut to = Vec::with_capacity(self.entities.len());
        for (e, above) in self.entities.iter_mut().zip(above) {
            e.name = names.unique(&e.name);
            to.push(refs.below(above.as_deref(), &e.name));
        }
        relink(&mut self.entities, &self.from, &to);
        let is = |r: &Room| {
            let i = r.at[0];
            plain(&to[i], &self.entities[i].name) + &r.name[old[i]..]
        };
        let is: Vec<String> = rooms.iter().map(is).collect();
        each_outward_portal(&mut self.entities, lib, &mut |name| {
            // (This one was not copied.)
            if let Some(other) = name.strip_prefix('/') {
                *name = other.into();
                return;
            }
            // A whole path before the end of another, which is how a person
            // writes it.
            let whole = was.iter().position(|w| w == name);
            let end = || was.iter().position(|w| name_matches(w, name));
            if let Some(i) = whole.or_else(end) {
                *name = is[i].clone();
            }
        });
    }
}

/// The fields a text can give a `T`: those its derived `Deserialize` asks for.
fn fields_of<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
    use serde::de::{self, Visitor, value::Error};
    struct Ask<'a>(&'a mut &'static [&'static str]);
    impl<'de> de::Deserializer<'de> for Ask<'_> {
        type Error = Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
            Err(de::Error::custom("only asked for its fields"))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Error> {
            *self.0 = fields;
            self.deserialize_any(v)
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
            option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier
            ignored_any
        }
    }
    let mut fields: &'static [&'static str] = &[];
    let _ = T::deserialize(Ask(&mut fields));
    fields
}

/// Names not to give again.
pub(crate) struct Names {
    taken: HashSet<String>,
    /// The last number tried for a name, so that a thousand copies of one do
    /// not each count from two.
    last: HashMap<String, usize>,
}

impl Names {
    pub fn of(scene: &Scene) -> Names {
        let mut taken = HashSet::new();
        scene.walk(|_, e| {
            taken.insert(e.name.clone());
        });
        let last = HashMap::new();
        Names { taken, last }
    }

    /// `base`, or `base-2`, `base-3`, .. when it is taken; taken from now on.
    pub fn unique(&mut self, base: &str) -> String {
        if self.taken.insert(base.into()) {
            return base.into();
        }
        let last = self.last.entry(base.into()).or_insert(1);
        loop {
            *last += 1;
            let name = format!("{base}-{last}");
            if self.taken.insert(name.clone()) {
                return name;
            }
        }
    }
}

/// Make the references `entities` hold follow a copy: one that names what
/// was at `from[i]`, or something under it, names the same at `to[i]`. Every
/// other reference stays. (`from` and `to` are the entities', in order.)
fn relink(entities: &mut [Entity], from: &[String], to: &[String]) {
    // (Of two entities with one path a reference means the first.)
    let mut moved: HashMap<&str, &str> = HashMap::new();
    for (from, to) in from.iter().zip(to) {
        moved.entry(from).or_insert(to);
    }
    let follow = |r: &str| {
        let mut end = r.len();
        while end > 0 {
            if let Some(to) = moved.get(&r[..end]) {
                return Some(format!("{to}{}", &r[end..]));
            }
            end = r[..end].rfind('/').unwrap_or(0);
        }
        None
    };
    let own = |r: &str| r == "." || r.starts_with("./");
    for e in entities {
        crate::changes::each_ref(e, false, &mut |r, of_instance| {
            // In what an instance changes or adds, `./x` is of that instance. So
            // one that was copied into a prefab has no name there: as it was
            // written, the check of the prefab says it is wrong.
            if of_instance && own(r) {
                return;
            }
            if let Some(to) = follow(r).filter(|to| !of_instance || !own(to)) {
                *r = to;
            }
        });
    }
}

/// The path of names a reference stands for, without the root of a prefab when
/// it is under it; `name` is what the reference names.
fn plain(r: &str, name: &str) -> String {
    match r.strip_prefix("./") {
        Some(below) => below.into(),
        None if r == "." => name.into(),
        None => r.into(),
    }
}

/// A bit for each target ([`Target::EVERY`]).
pub(crate) const EVERY_TARGET: u8 = (1 << Target::EVERY.len()) - 1;

/// Where an entity and what is above it are: the targets they are seen on, and
/// those none of them is taken out of ([`Variant::removes`]). Cells and
/// portals are on the first alone; an entity with a collision is on both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct On {
    pub seen: u8,
    pub kept: u8,
}

impl On {
    pub const EVERY: On = On {
        seen: EVERY_TARGET,
        kept: EVERY_TARGET,
    };
    pub const NOWHERE: On = On { seen: 0, kept: 0 };

    /// `e` itself, what is above it apart.
    pub fn of(e: &Entity) -> On {
        let bits = Target::EVERY.iter().enumerate();
        let kept = bits.fold(0, |all, (i, target)| {
            let removed = Variant::removes(e.platforms.get(*target), e.visible);
            all | u8::from(!removed) << i
        });
        On {
            seen: shown_on(e),
            kept,
        }
    }

    /// `own`, under what `self` is.
    pub fn and(self, own: On) -> On {
        On {
            seen: self.seen & own.seen,
            kept: self.kept & own.kept,
        }
    }

    /// The targets `e`, whose place this is, is an entity on: what a reference
    /// may name.
    pub fn named(self, e: &Entity) -> u8 {
        if crate::resolve::is_solid(e) {
            self.kept
        } else {
            self.seen
        }
    }
}

/// The targets `e` itself is shown on, what is above it apart.
pub(crate) fn shown_on(e: &Entity) -> u8 {
    if e.platforms.is_empty() {
        return if e.visible { EVERY_TARGET } else { 0 };
    }
    let bits = Target::EVERY.iter().enumerate();
    bits.fold(0, |all, (i, target)| {
        let shown = Variant::shows(e.platforms.get(*target), e.visible);
        all | u8::from(shown) << i
    })
}

/// A cell, for a portal to name: it does by the end of its path.
pub(crate) struct Room {
    /// The entity of the document it is, or the instance it is in.
    pub at: Vec<usize>,
    /// Its path of names, down into the prefabs.
    pub name: String,
    /// The name paths of the roots of the prefab instances it is in, outermost
    /// first: a portal in one of them looks there first (issue #360).
    pub within: Vec<String>,
    /// The targets it is shown on ([`shown_on`]), and those it will be on.
    pub shown: [u8; 2],
    /// Is it, or something above it, written as not visible?
    hidden: bool,
}

impl Room {
    /// Every cell in `entities`, in the order a portal takes the first of two:
    /// that of the tree, what is not visible after the rest.
    pub(crate) fn all(entities: &[Entity], lib: &Library) -> Vec<Room> {
        let mut rooms = Room::tree(entities, lib, &|_| None);
        // (Stable: each kind keeps the order of the tree.)
        rooms.sort_by_key(|r| r.hidden);
        rooms
    }

    /// Every cell in the order of the tree. `into` says, of the path of an
    /// entity that goes, on which targets what will be above it is shown.
    pub(crate) fn tree(
        entities: &[Entity],
        lib: &Library,
        into: &dyn Fn(&[usize]) -> Option<u8>,
    ) -> Vec<Room> {
        /// What is above the entity of a visit, and it: as [`Room`] says it.
        #[derive(Clone, Copy)]
        struct Over {
            hidden: bool,
            shown: [u8; 2],
        }
        struct Walk<'a> {
            lib: &'a Library,
            into: &'a dyn Fn(&[usize]) -> Option<u8>,
            /// The prefabs met, and whether there is a cell in them.
            cells: HashMap<String, bool>,
            rooms: Vec<Room>,
            /// The roots of the instances around the visit ([`Room::within`]).
            within: Vec<String>,
        }
        impl Walk<'_> {
            /// `at`: where `e`, or the instance it is in (`part`), is. `above`:
            /// the path of names over it, to the last `/`.
            fn visit(
                &mut self,
                e: &Entity,
                at: &[usize],
                above: &str,
                mut over: Over,
                part: bool,
                around: &mut Around,
            ) {
                crate::tally::visit();
                let is_cell = matches!(e.vis, Some(VisComponent::Cell { .. }));
                let inst = e.prefab.as_ref();
                let inst = inst.filter(|i| self.adds_cells(i) || self.has_cells(&i.path));
                if !is_cell && inst.is_none() && e.children.is_empty() {
                    return;
                }
                over.hidden |= !e.visible;
                if !part && let Some(into) = (self.into)(at) {
                    over.shown[1] = into;
                }
                let own = shown_on(e);
                over.shown = over.shown.map(|above| above & own);
                let name = format!("{above}{}", e.name);
                let below = format!("{name}/");
                if is_cell {
                    let at = at.to_vec();
                    self.rooms.push(Room {
                        at,
                        name,
                        within: self.within.clone(),
                        shown: over.shown,
                        hidden: over.hidden,
                    });
                }
                if let Some(inst) = inst {
                    self.lib.inside(inst, around, |root, around| {
                        self.within.push(format!("{below}{}", root.name));
                        self.visit(root, at, &below, over, true, around);
                        self.within.pop();
                    });
                }
                for (i, c) in e.children.iter().enumerate() {
                    let own = (!part).then(|| [at, &[i]].concat());
                    let at = own.as_deref().unwrap_or(at);
                    let out = around.go(around.file_of(c));
                    self.visit(c, at, &below, over, part, around);
                    around.back(out);
                }
            }

            /// Is there a cell in what `inst` adds to its prefab, or in a
            /// prefab that is in that?
            fn adds_cells(&mut self, inst: &PrefabInstance) -> bool {
                let mut any = false;
                for o in &inst.overrides {
                    each_held(&o.added, &mut |e| {
                        any |= matches!(e.vis, Some(VisComponent::Cell { .. }));
                        any = any || e.prefab.as_ref().is_some_and(|i| self.has_cells(&i.path));
                    });
                }
                any
            }

            /// Most prefabs have none, and a scene has thousands of instances
            /// of them: those are not opened.
            fn has_cells(&mut self, prefab: &str) -> bool {
                if let Some(known) = self.cells.get(prefab) {
                    return *known;
                }
                let has = has_cells(prefab, self.lib);
                self.cells.insert(prefab.into(), has);
                has
            }
        }
        let mut walk = Walk {
            lib,
            into,
            cells: HashMap::new(),
            rooms: Vec::new(),
            within: Vec::new(),
        };
        for (i, e) in entities.iter().enumerate() {
            let around = &mut Around::default();
            let over = Over {
                hidden: false,
                shown: [EVERY_TARGET; 2],
            };
            walk.visit(e, &[i], "", over, false, around);
        }
        walk.rooms
    }
}

/// Is there a cell in the prefab at `path`, or in one that is in it?
fn has_cells(path: &str, lib: &Library) -> bool {
    let mut any = false;
    let mut met = HashSet::from([path.to_string()]);
    let mut left = vec![path.to_string()];
    while let Some(prefab) = left.pop().filter(|_| !any) {
        let Some(prefab) = lib.prefabs.get(&prefab) else {
            continue;
        };
        each_held(std::slice::from_ref(&prefab.root), &mut |e| {
            any |= matches!(e.vis, Some(VisComponent::Cell { .. }));
            if let Some(inst) = &e.prefab
                && met.insert(inst.path.clone())
            {
                left.push(inst.path.clone());
            }
        });
    }
    any
}

pub(crate) fn has_portals(entities: &[Entity]) -> bool {
    let mut any = false;
    each_held(entities, &mut |e| {
        any |= matches!(e.vis, Some(VisComponent::Portal { .. }));
    });
    any
}

/// Tell `f` the names of cells the portals hold that are looked for in the
/// whole document. One that an instance adds to its prefab and that names a
/// cell of that instance means that cell (issue #360): it goes where the
/// instance goes, and its name stays.
pub(crate) fn each_outward_portal(
    entities: &mut [Entity],
    lib: &Library,
    f: &mut dyn FnMut(&mut String),
) {
    for e in entities {
        if let Some(VisComponent::Portal { a, b, .. }) = &mut e.vis {
            f(a);
            f(b);
        }
        if adds_portals(e) {
            let own = own_cells(e, lib);
            for o in e.prefab.iter_mut().flat_map(|i| &mut i.overrides) {
                each_mut(&mut o.added, &mut |e| {
                    if let Some(VisComponent::Portal { a, b, .. }) = &mut e.vis {
                        for name in [a, b] {
                            if !own.iter().any(|r| name_matches(&r.name, name)) {
                                f(name);
                            }
                        }
                    }
                });
            }
        }
        each_outward_portal(&mut e.children, lib, f);
    }
}

/// Does the instance `e` add a portal to its prefab?
fn adds_portals(e: &Entity) -> bool {
    let overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    overrides.into_iter().any(|o| has_portals(&o.added))
}

/// The cells of `e`'s instance that a portal it adds looks among first, by
/// their names from `e` down: none when it adds no portal. (Not those of the
/// children beside the prefab's own, which are no part of it.)
fn own_cells(e: &Entity, lib: &Library) -> Vec<Room> {
    let prefab = e.prefab.as_ref().filter(|_| adds_portals(e));
    let Some(prefab) = prefab.and_then(|i| lib.prefabs.get(&i.path)) else {
        return Vec::new();
    };
    let root = format!("{}/{}", e.name, prefab.root.name);
    let mut rooms = Room::all(std::slice::from_ref(e), lib);
    rooms.retain(|r| r.within.first() == Some(&root) && r.shown[0] != 0);
    rooms
}

/// The entities a file has in `list`: those under each and those an instance
/// adds to its prefab (issue #334).
fn each_held(list: &[Entity], f: &mut dyn FnMut(&Entity)) {
    for e in list {
        f(e);
        for o in e.prefab.iter().flat_map(|i| &i.overrides) {
            each_held(&o.added, f);
        }
        each_held(&e.children, f);
    }
}

/// [`each_held`], to change them.
fn each_mut(list: &mut [Entity], f: &mut dyn FnMut(&mut Entity)) {
    for e in list {
        f(e);
        for o in e.prefab.iter_mut().flat_map(|i| &mut i.overrides) {
            each_mut(&mut o.added, f);
        }
        each_mut(&mut e.children, f);
    }
}

/// `paths` in the order of the tree, without those under another of them:
/// what is done to an entity is done to what is under it.
pub fn top_level(paths: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut sorted: Vec<&Vec<usize>> = paths.iter().filter(|p| !p.is_empty()).collect();
    sorted.sort();
    let mut top: Vec<Vec<usize>> = Vec::new();
    for p in sorted {
        // (Sorted, what is under an entity comes right after it.)
        if !top.last().is_some_and(|t| p.starts_with(t)) {
            top.push(p.clone());
        }
    }
    top
}

/// Which children of which parents some entities are ([`top_level`] made the
/// list).
struct Picked(BTreeMap<Vec<usize>, Vec<usize>>);

impl Picked {
    fn of(top: &[Vec<usize>]) -> Picked {
        let mut of: BTreeMap<Vec<usize>, Vec<usize>> = BTreeMap::new();
        for p in top {
            let (at, parent) = p.split_last().expect("a path of an entity");
            of.entry(parent.to_vec()).or_default().push(*at);
        }
        Picked(of)
    }

    /// How many of them are children of `parent` before its number `at`.
    fn before(&self, parent: &[usize], at: usize) -> usize {
        let of = self.0.get(parent);
        of.map_or(0, |of| of.partition_point(|i| *i < at))
    }

    /// Each list of children that has any of them, with which they are. The
    /// last parents come first: what changes in one list does not move those
    /// still to come.
    fn each_list(
        &self,
        scene: &mut Scene,
        mut f: impl FnMut(&[usize], &[usize], &mut Vec<Entity>),
    ) {
        for (parent, which) in self.0.iter().rev() {
            if let Some(list) = children(scene, parent) {
                f(parent, which, list);
            }
        }
    }
}

fn children<'a>(scene: &'a mut Scene, parent: &[usize]) -> Option<&'a mut Vec<Entity>> {
    match parent {
        [] => Some(&mut scene.entities),
        p => Some(&mut scene.get_mut(p)?.children),
    }
}

/// Put `entities` before child number `at` of `parent`, or after the last.
fn put(
    scene: &mut Scene,
    parent: Option<&[usize]>,
    at: usize,
    mut entities: Vec<Entity>,
) -> Option<Vec<Vec<usize>>> {
    let parent = parent.unwrap_or(&[]);
    if !parent.is_empty() {
        // (They are in their root's file.)
        entities.iter_mut().for_each(crate::level::clear);
    }
    let list = children(scene, parent)?;
    let at = at.min(list.len());
    let paths = (at..at + entities.len()).map(|i| [parent, &[i]].concat());
    let paths = paths.collect();
    list.splice(at..at, entities);
    Some(paths)
}

impl Scene {
    /// Take out the entities at `paths`, each with what is under it, in the
    /// order of the tree.
    pub fn take(&mut self, paths: &[Vec<usize>]) -> Vec<Entity> {
        let mut taken: Vec<(Vec<usize>, Entity)> = Vec::new();
        Picked::of(&top_level(paths)).each_list(self, |parent, which, list| {
            let mut which = which.iter().peekable();
            let mut kept = Vec::with_capacity(list.len());
            for (i, e) in std::mem::take(list).into_iter().enumerate() {
                match which.next_if_eq(&&i) {
                    Some(_) => taken.push(([parent, &[i]].concat(), e)),
                    None => kept.push(e),
                }
            }
            *list = kept;
        });
        taken.sort_by(|a, b| a.0.cmp(&b.0));
        taken.into_iter().map(|(_, e)| e).collect()
    }

    /// Move the entities at `paths` under `parent` (`None`: to the root),
    /// before its child number `at` as they are now, or after the last; they
    /// keep the order they have in the tree. What is a root then stays in the
    /// file of the level it was in. Returns where they are; `None`, and nothing
    /// moves, with no parent there or one that is among them.
    pub fn move_to(
        &mut self,
        paths: &[Vec<usize>],
        parent: Option<&[usize]>,
        at: usize,
    ) -> Option<Vec<Vec<usize>>> {
        let top = top_level(paths);
        let mut parent = parent.unwrap_or(&[]).to_vec();
        if top.iter().any(|p| parent.starts_with(p)) {
            return None;
        }
        children(self, &parent)?;
        // Where both are once those before them are gone.
        let picked = Picked::of(&top);
        let at = at - picked.before(&parent, at);
        let was = parent.clone();
        for d in 0..was.len() {
            parent[d] -= picked.before(&was[..d], was[d]);
        }
        let there = top.iter().filter(|p| self.get(p).is_some());
        let files: Vec<u16> = there.map(|p| self.entities[p[0]].part).collect();
        let mut entities = self.take(&top);
        for (e, file) in entities.iter_mut().zip(files) {
            e.part = file;
        }
        put(self, Some(&parent), at, entities)
    }

    /// Copy the entities at `paths`, each copy right after its own; `change`
    /// is told of every one. References among them are to the copies, as when
    /// they are pasted, and a root's copy is in its file. Returns where the
    /// copies are.
    pub fn duplicate(
        &mut self,
        paths: &[Vec<usize>],
        refs: Refs,
        lib: &Library,
        change: impl FnMut(&mut Entity),
    ) -> Vec<Vec<usize>> {
        let mut top = top_level(paths);
        top.retain(|p| self.get(p).is_some());
        let mut clip = Clip::of(self, &top, refs, lib);
        let above = |p: &Vec<usize>| match &p[..p.len() - 1] {
            [] => None,
            parent => refs.name(self, parent),
        };
        let above: Vec<Option<String>> = top.iter().map(above).collect();
        clip.settle(self, &above, refs, lib);
        for (copy, own) in clip.entities.iter_mut().zip(&top) {
            copy.part = self.get(own).map_or(0, |own| own.part);
        }
        clip.entities.iter_mut().for_each(change);
        let picked = Picked::of(&top);
        let mut copies: HashMap<&[usize], Entity> =
            top.iter().map(Vec::as_slice).zip(clip.entities).collect();
        picked.each_list(self, |parent, which, list| {
            let copy = |at: &usize| (*at, copies.remove(&[parent, &[*at]].concat()[..]));
            let mut mine = which.iter().map(copy).peekable();
            let mut all = Vec::with_capacity(list.len() + which.len());
            for (i, e) in std::mem::take(list).into_iter().enumerate() {
                all.push(e);
                all.extend(mine.next_if(|(at, _)| *at == i).and_then(|(_, copy)| copy));
            }
            *list = all;
        });
        // A copy is after its own, and all are after the copies before them.
        let moved = |p: &Vec<usize>| {
            let at = |d: usize| p[d] + picked.before(&p[..d], p[d]);
            let mut path: Vec<usize> = (0..p.len()).map(at).collect();
            *path.last_mut().expect("a path of an entity") += 1;
            path
        };
        top.iter().map(moved).collect()
    }
}
