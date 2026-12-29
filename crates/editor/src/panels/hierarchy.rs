//! Hierarchy: the scene's entity tree (Blender outliner / Unity hierarchy).
//! Drag rows onto each other to parent, between two to order them, onto the
//! empty area to unparent; double-click or F2 renames; right-click for
//! everything else. What a search is: `trino_scene::search` (ADR 0110).

use std::collections::{HashMap, HashSet};

use crate::parts::{PARTS, split};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use trino_asset_pipeline::{Primitive, Shape};
use trino_scene::clip::top_level;
use trino_scene::search::{Query, Search};
use trino_scene::{Entity, PrefabInstance};

use crate::app::{App, Cmd};
use crate::dialogs::Dialog;
use crate::theme::{self, c, icon};
use crate::viewport::AssetPayload;

/// What a drag from the Hierarchy carries, wherever it is dropped
/// (`theme::dropped::<RowDrag>`).
#[derive(Clone, Debug)]
pub struct RowDrag {
    /// The entity of the row under the pointer.
    pub row: Vec<usize>,
    /// It, or everything selected when it is: in the order of the tree, and
    /// none under another.
    pub paths: Vec<Vec<usize>>,
}

impl RowDrag {
    /// Can they go under `to`? (Not into themselves.)
    fn fits(&self, to: &Place) -> bool {
        let to = to.parent.as_deref().unwrap_or_default();
        !self.paths.iter().any(|p| to.starts_with(p))
    }
}

/// Where dropped rows go: before number `at` of the children of `parent`
/// (`None`: the root), or after the last. Among the roots of a level in
/// several files, in which of them.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    parent: Option<Vec<usize>>,
    at: usize,
    file: Option<usize>,
}

struct Row {
    path: Vec<usize>,
    depth: usize,
    name: String,
    glyph: &'static str,
    color: Color32,
    has_children: bool,
    visible: bool,
    prefab: Option<String>,
    /// For a part of an instance, what it is to it.
    part: Option<State>,
    /// Shown for what is under it, not found by the search.
    above: bool,
    /// One of the level's files (issue #337), over its roots: 0 is its own,
    /// `i` its part `i - 1`.
    file: Option<usize>,
}

/// What `App::collapsed` calls the row of one of the level's files. (No
/// entity has such an index, and [`PARTS`] is the step into an instance.)
pub fn file_row(whose: usize) -> Vec<usize> {
    vec![PARTS - 1 - whose]
}

/// The file whose row `path` is: what [`file_row`] undoes.
fn row_file(path: &[usize]) -> Option<usize> {
    let [at] = path else { return None };
    let whose = (PARTS - 1).checked_sub(*at)?;
    (whose <= usize::from(u16::MAX)).then_some(whose)
}

pub fn entity_glyph(e: &Entity) -> (&'static str, Color32) {
    if e.prefab.is_some() {
        (icon::PACKAGE, c::PREFAB)
    } else if e.model.is_some() {
        (icon::CUBE, c::MODEL)
    } else if e.sprite.is_some() {
        (icon::IMAGE, c::SPRITE)
    } else if e.camera.is_some() {
        (icon::VIDEO_CAMERA, c::CAMERA)
    } else if e.particles.is_some() {
        (icon::SPARKLE, c::TRIGGER)
    } else if !e.children.is_empty() {
        (icon::FOLDER, c::TEXT_WEAK)
    } else {
        (icon::MAP_PIN, c::TEXT_WEAK)
    }
}

/// A scene with more entities than this has only the rows in sight, and a
/// panel's height around them, laid out: ten thousand cost the panel tens of
/// milliseconds a frame.
const ALL_ROWS: usize = 300;

/// How far a level is to the right of the one above it.
const STEP: f32 = 14.0;
/// Where the glyph of the first level is.
const LEFT: f32 = 26.0;

/// The rows a frame lays out, each with its place in the list.
struct Rows {
    laid: Vec<(usize, Row)>,
    /// How many the list has.
    all: usize,
}

/// The tree as the panel lists it: every row there is, laid out or not. It is
/// made again when the tree, the library, the groups open or the search
/// change, and not on every frame.
#[derive(Default)]
pub struct Outline {
    of: Option<Of>,
    /// In the order of the tree: by path, an instance's parts after it. In a
    /// level in several files, the roots of each under its row.
    lines: Vec<Line>,
    /// The lines of each of those files, its row first; none in one file.
    files: Vec<std::ops::Range<usize>>,
    /// The entities the search finds, in the order of the tree; none without a
    /// search.
    found: Vec<Vec<usize>>,
    /// How many more it matches that are in files put away, and so not found.
    away: usize,
    /// Which of the level's files have roots.
    rooted: Vec<bool>,
    /// What is wrong with the search.
    wrong: Option<String>,
    folds: Folds,
}

/// The groups closed and the instances opened by hand, with their names. They
/// are kept by place, and an edit, an undo or another program's save gives
/// them others.
#[derive(Default)]
struct Folds {
    /// The document, and how many entities it had.
    of: (u64, usize),
    named: Vec<(Vec<usize>, String)>,
}

/// What an [`Outline`] was made from: the revisions of the tree, the library,
/// the groups closed and the instances opened, the search, and the files put
/// away.
type Of = ([u64; 4], String, Vec<u16>);

struct Line {
    /// The entity's, or the part's ([`crate::parts`]).
    path: Vec<usize>,
    depth: usize,
    part: Option<Part>,
    /// Shown for what is under it, not found by the search.
    above: bool,
    /// The row of one of the level's files: its path is [`file_row`].
    file: Option<usize>,
}

/// A row that is no entity of the document: a part of a prefab instance.
struct Part {
    name: String,
    glyph: &'static str,
    visible: bool,
    has_children: bool,
    /// The prefab it is itself an instance of.
    prefab: Option<String>,
    state: State,
}

/// What a part is to the instance it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// As the prefab has it.
    Same,
    /// The instance changes something in it.
    Changed,
    /// The instance's own.
    Added,
    /// The instance does without it. (The row is of no part.)
    Gone,
}

/// Does `a` come before `b` in the list? An instance's parts come before its
/// own children.
fn before(a: &[usize], b: &[usize]) -> bool {
    let place = |p: &usize| p.wrapping_add(1);
    const { assert!(PARTS.wrapping_add(1) == 0) };
    a.iter().map(place).lt(b.iter().map(place))
}

impl Outline {
    /// Bring it up to `app` and its search.
    pub fn follow(&mut self, app: &mut App) {
        app.doc.sync();
        let revs = |app: &App| {
            [
                app.doc.tree_rev(),
                app.lib.rev(),
                app.collapsed.rev(),
                app.expanded.rev(),
            ]
        };
        let same =
            |(r, f, a): &Of| *r == revs(app) && *f == app.hierarchy_filter && *a == app.doc.away();
        if self.of.as_ref().is_some_and(same) {
            return;
        }
        self.folds.follow(app);
        self.of = Some((revs(app), app.hierarchy_filter.clone(), app.doc.away()));
        self.lines.clear();
        self.files.clear();
        self.found.clear();
        self.away = 0;
        self.rooted.clear();
        self.wrong = None;
        let query = match Query::parse(&app.hierarchy_filter) {
            Ok(query) => query,
            Err(e) => {
                self.wrong = Some(e);
                return;
            }
        };
        if !query.is_empty() {
            let mut search = Search::new(&query, &app.lib);
            app.doc.scene.walk(|path, e| {
                if search.finds(e) {
                    match app.doc.is_away(path) {
                        true => self.away += 1,
                        false => self.found.push(path.to_vec()),
                    }
                }
            });
            if self.found.is_empty() {
                return;
            }
        }
        let scene = &app.doc.scene;
        if scene.parts.is_empty() {
            self.list(app, &scene.entities, &mut Vec::new());
            return;
        }
        // The level's files, each over its roots.
        let mut files = vec![Vec::new(); scene.parts.len() + 1];
        for (i, e) in scene.entities.iter().enumerate() {
            if let Some(roots) = files.get_mut(usize::from(e.part)) {
                roots.push((i, e));
            }
        }
        self.rooted = files.iter().map(|roots| !roots.is_empty()).collect();
        let put_away = app.doc.away();
        let searching = !self.found.is_empty();
        for (whose, roots) in files.into_iter().enumerate() {
            if searching && !roots.iter().any(|(i, _)| self.finds(&[*i]).1) {
                continue;
            }
            let row = file_row(whose);
            let away = put_away.contains(&(whose as u16));
            let open = !away && (searching || !app.collapsed.contains(&row));
            let start = self.lines.len();
            self.lines.push(Line {
                path: row,
                depth: 0,
                part: None,
                above: false,
                file: Some(whose),
            });
            if open {
                for (i, e) in roots {
                    self.one(app, i, e, &mut Vec::new());
                }
            }
            self.files.push(start..self.lines.len());
        }
    }

    /// What the search finds, or what is wrong with it.
    pub fn found(&self) -> Result<&[Vec<usize>], &str> {
        match &self.wrong {
            Some(wrong) => Err(wrong),
            None => Ok(&self.found),
        }
    }

    /// How many the search matches in files put away.
    pub fn found_away(&self) -> usize {
        self.away
    }

    /// Does the search find the entity at `path`, or something under it?
    fn finds(&self, path: &[usize]) -> (bool, bool) {
        let at = self.found.partition_point(|f| f.as_slice() < path);
        let next = self.found.get(at);
        let (it, under) = (|f| f == path, |f: &Vec<usize>| f.starts_with(path));
        (next.is_some_and(it), next.is_some_and(under))
    }

    /// Add the rows of `list`, under `path`.
    fn list(&mut self, app: &App, list: &[Entity], path: &mut Vec<usize>) {
        for (i, e) in list.iter().enumerate() {
            self.one(app, i, e, path);
        }
    }

    /// Add the rows of `e`, number `i` under `path`.
    fn one(&mut self, app: &App, i: usize, e: &Entity, path: &mut Vec<usize>) {
        let searching = !self.found.is_empty();
        // (Under the row of its file, everything is a level to the right.)
        let shift = usize::from(!app.doc.scene.parts.is_empty());
        trino_scene::tally::visit();
        path.push(i);
        let (it, under) = self.finds(path);
        if !searching || under {
            self.lines.push(Line {
                path: path.clone(),
                depth: path.len() - 1 + shift,
                part: None,
                above: searching && !it,
                file: None,
            });
            // Prefab instances start collapsed.
            let open = if e.prefab.is_some() {
                app.expanded.contains(path)
            } else {
                !app.collapsed.contains(path) || searching
            };
            if open {
                if let Some(inst) = &e.prefab
                    && let Ok((root, _)) = app.lib.expand(inst)
                {
                    path.push(PARTS);
                    self.part(app, &Says::new(inst), &root, path, Some(String::new()));
                    path.pop();
                }
                self.list(app, &e.children, path);
            }
        }
        path.pop();
    }

    /// Add the row of the part `e`, which is at `path`, and those under it.
    /// `target` is its name in the overrides; `None` for what the instance
    /// adds.
    fn part(
        &mut self,
        app: &App,
        says: &Says,
        e: &Entity,
        path: &mut Vec<usize>,
        target: Option<String>,
    ) {
        let shift = usize::from(!app.doc.scene.parts.is_empty());
        let said = target.as_ref().and_then(|t| says.of.get(t.as_str()));
        let state = match (&target, said) {
            (None, _) => State::Added,
            (_, Some(said)) if said.changed => State::Changed,
            _ => State::Same,
        };
        self.lines.push(Line {
            path: path.clone(),
            depth: path.len() - 1 + shift,
            part: Some(Part {
                name: e.name.clone(),
                glyph: entity_glyph(e).0,
                visible: e.visible,
                has_children: !e.children.is_empty() || said.is_some_and(|s| !s.gone.is_empty()),
                prefab: e.prefab.as_ref().map(|i| i.path.clone()),
                state,
            }),
            above: false,
            file: None,
        });
        if app.collapsed.contains(path) {
            return;
        }
        let theirs = e.children.len() - said.map_or(0, |s| s.added.min(e.children.len()));
        for (i, child) in e.children.iter().enumerate() {
            let below = target.as_ref().filter(|_| i < theirs);
            // (A name finds the first of it: nothing said is the next one's.)
            let next = e.children[..i].iter().any(|c| c.name == child.name);
            let below = below.map(|t| match t.as_str() {
                "" if next => format!("\0{}", child.name),
                "" => child.name.clone(),
                t if next => format!("\0{t}/{}", child.name),
                t => format!("{t}/{}", child.name),
            });
            path.push(i);
            self.part(app, says, child, path, below);
            path.pop();
        }
        let gone = said.into_iter().flat_map(|s| &s.gone).enumerate();
        for (i, name) in gone {
            // (Where no part is.)
            let path = [&path[..], &[e.children.len() + i]].concat();
            self.lines.push(Line {
                depth: path.len() - 1 + shift,
                path,
                part: Some(Part {
                    name: name.to_string(),
                    glyph: icon::TRASH,
                    visible: true,
                    has_children: false,
                    prefab: None,
                    state: State::Gone,
                }),
                above: false,
                file: None,
            });
        }
    }

    /// Which row is the entity's, or the part's, at `path`.
    fn row_of(&self, path: &[usize]) -> Option<usize> {
        let in_order = |lines: std::ops::Range<usize>| {
            let at =
                lines.start + self.lines[lines.clone()].partition_point(|l| before(&l.path, path));
            (lines.contains(&at) && self.lines[at].path == path).then_some(at)
        };
        if self.files.is_empty() {
            return in_order(0..self.lines.len());
        }
        // (The order is that of the tree within a file, not across them.)
        self.files.iter().find_map(|f| {
            let row = (self.lines[f.start].path == path).then_some(f.start);
            row.or_else(|| in_order(f.start + 1..f.end))
        })
    }

    /// Where rows dropped on the edge over line `at` go. The groups that end
    /// there leave a choice of levels: `level` is the one the pointer is at,
    /// and `top` the highest there may be. The level of the row it is, too.
    fn edge(&self, at: usize, level: usize, top: usize) -> Option<(Place, usize)> {
        // (A file's row ends the rows of the one before, and is no entity.)
        let entity = |l: &&Line| l.file.is_none();
        let below = self.lines.get(at).filter(entity);
        let above = at.checked_sub(1).and_then(|i| self.lines.get(i));
        let shift = usize::from(!self.files.is_empty());
        let file = at.checked_sub(1).and_then(|i| {
            let section = self.files.iter().find(|f| f.contains(&i))?;
            self.lines[section.start].file
        });
        if !self.files.is_empty() && file.is_none() {
            return None;
        }
        let above = above.filter(entity);
        let high = above.map_or(0, |l| l.path.len() - 1);
        let low = below.map_or(0, |l| l.depth - shift).max(top);
        let level = level.saturating_sub(shift).min(high).max(low);
        // After the one above at that level, or before the one below. (After the
        // parts of an instance come its own children, from the first on.)
        let (path, after) = match above {
            Some(l) if high >= level => (Some(&l.path[..=level]), 1),
            _ => (below.map(|l| &l.path[..]), 0),
        };
        let Some(path) = path else {
            // A file with no row under it: among its roots, the last.
            let place = Place {
                parent: None,
                at: usize::MAX,
                file,
            };
            return (!self.files.is_empty()).then_some((place, shift));
        };
        let (last, parent) = path.split_last().filter(|(_, p)| p.len() == level)?;
        // (Nothing goes between an instance and its parts.)
        if (*last, after) == (PARTS, 0) {
            return None;
        }
        let place = Place {
            parent: (!parent.is_empty()).then(|| parent.to_vec()),
            at: match *last {
                PARTS => 0,
                last => last + after,
            },
            file: file.filter(|_| parent.is_empty()),
        };
        Some((place, level + shift))
    }

    /// The entities of the rows from the one at `a` to the one at `b`, first
    /// `a`; `None` when either has no row. Under a search, those it found: what
    /// is done to one that is there for them is done to all it hides. (The two
    /// were pointed at, whatever they are.)
    fn between(&self, a: &[usize], b: &[usize]) -> Option<Vec<Vec<usize>>> {
        let (a, b) = (self.row_of(a)?, self.row_of(b)?);
        let one = |at: usize| {
            let l = &self.lines[at];
            let gone = l.part.as_ref().is_some_and(|p| p.state == State::Gone);
            let entity = l.file.is_none() && !gone;
            (entity && (!l.above || at == a || at == b)).then_some(&l.path)
        };
        let rows: Vec<_> = (a.min(b)..=a.max(b)).filter_map(one).collect();
        let entities: HashSet<&[usize]> = rows.iter().map(|p| p.as_slice()).collect();
        // (An instance is there with its parts.)
        let with_its = |p: &&Vec<usize>| split(p).is_some_and(|(i, _)| entities.contains(i));
        let rows = rows.into_iter().filter(|p| !with_its(p));
        let mut all: Vec<_> = rows.cloned().collect();
        if a > b {
            all.rotate_right(1);
        }
        Some(all)
    }

    /// The rows `in_sight`, and those of the entities in `always` wherever
    /// they are: the one to scroll to, the one being renamed or dragged.
    fn rows(&self, app: &App, in_sight: std::ops::Range<usize>, always: &[Vec<usize>]) -> Rows {
        let all = self.lines.len();
        let mut lay: Vec<usize> = (in_sight.start.min(all)..in_sight.end.min(all)).collect();
        lay.extend(always.iter().filter_map(|p| self.row_of(p)));
        lay.sort_unstable();
        lay.dedup();
        let row = |at: usize| {
            let line = &self.lines[at];
            let path = line.path.clone();
            if let Some(whose) = line.file {
                let scene = &app.doc.scene;
                let part = whose.checked_sub(1).and_then(|i| scene.parts.get(i));
                let away = app.doc.away().contains(&(whose as u16));
                let has_roots = self.rooted.get(whose) == Some(&true);
                return Some(Row {
                    path,
                    depth: 0,
                    name: part.unwrap_or(&scene.name).clone(),
                    glyph: icon::FILE,
                    color: c::TEXT_WEAK,
                    has_children: has_roots && !away,
                    visible: !away,
                    prefab: None,
                    part: None,
                    above: false,
                    file: Some(whose),
                });
            }
            if let Some(part) = &line.part {
                return Some(Row {
                    path,
                    depth: line.depth,
                    name: part.name.clone(),
                    glyph: part.glyph,
                    color: match part.state {
                        State::Added => c::OK,
                        State::Gone => c::ERROR,
                        _ => c::PREFAB.gamma_multiply(0.7),
                    },
                    has_children: part.has_children,
                    visible: part.visible,
                    prefab: part.prefab.clone(),
                    part: Some(part.state),
                    above: false,
                    file: None,
                });
            }
            let e = app.doc.scene.get(&path)?;
            let (glyph, color) = entity_glyph(e);
            Some(Row {
                path,
                depth: line.depth,
                name: e.name.clone(),
                glyph,
                color,
                has_children: !e.children.is_empty() || e.prefab.is_some(),
                visible: e.visible,
                prefab: e.prefab.as_ref().map(|p| p.path.clone()),
                part: None,
                above: line.above,
                file: None,
            })
        };
        let laid = lay.into_iter().filter_map(|at| Some((at, row(at)?)));
        Rows {
            laid: laid.collect(),
            all,
        }
    }
}

/// What an instance says of its parts, by their names.
struct Says<'a> {
    of: HashMap<String, Said<'a>>,
}

#[derive(Default)]
struct Said<'a> {
    changed: bool,
    added: usize,
    /// The names of those under it that it does without.
    gone: Vec<&'a str>,
}

impl Says<'_> {
    fn new(inst: &trino_scene::PrefabInstance) -> Says<'_> {
        let mut of: HashMap<String, Said> = HashMap::new();
        for o in &inst.overrides {
            let target = o.target.trim_matches('/');
            if o.removed {
                let (up, name) = target.rsplit_once('/').unwrap_or(("", target));
                of.entry(up.to_string()).or_default().gone.push(name);
                continue;
            }
            let said = of.entry(target.to_string()).or_default();
            said.added += o.added.len();
            let mut what = o.changes().into_iter();
            said.changed |= what.any(|c| !matches!(c, trino_scene::Changed::Added { .. }));
        }
        Says { of }
    }
}

impl Folds {
    /// Whatever was folded and has another place now is folded there.
    fn follow(&mut self, app: &mut App) {
        let of = (app.doc.id(), app.doc.entities());
        let scene = &app.doc.scene;
        // (A file's row goes by the file's name, the level's own by none.)
        let called = |p: &[usize]| match row_file(p) {
            Some(0) => Some(String::new()),
            Some(whose) => scene.parts.get(whose - 1).cloned(),
            None => scene.draw_name(p),
        };
        let gone = |(p, name): &&(Vec<usize>, String)| called(p).as_ref() != Some(name);
        if self.of.0 == of.0 && self.named.iter().any(|f| gone(&f)) {
            // By its path of names, or by its name when only one has it.
            let mut now: HashMap<String, Option<Vec<usize>>> = HashMap::new();
            scene.walk(|p, e| {
                let path = scene.draw_name(p).expect("it is there");
                now.entry(path).or_insert_with(|| Some(p.to_vec()));
                let name = now.entry(format!("/{}", e.name));
                name.and_modify(|p| *p = None)
                    .or_insert_with(|| Some(p.to_vec()));
            });
            let mut moves = Vec::new();
            for (p, name) in self.named.iter().filter(gone) {
                if row_file(p).is_some() {
                    let now = scene.parts.iter().position(|part| part == name);
                    moves.push((p.clone(), now.map(|i| file_row(i + 1))));
                    continue;
                }
                let last = &name[name.rfind('/').map_or(0, |i| i + 1)..];
                let to = now.get(name).or_else(|| now.get(&format!("/{last}")));
                // (With as many entities as before, it has another name.)
                let to = to
                    .cloned()
                    .flatten()
                    .or((self.of.1 == of.1).then(|| p.clone()));
                moves.push((p.clone(), to));
            }
            for set in [&mut app.collapsed, &mut app.expanded] {
                // (All of them out before any goes in: two may change places.)
                let mine: Vec<_> = moves.iter().filter(|(p, _)| set.contains(p)).collect();
                for (p, _) in &mine {
                    set.remove(p);
                }
                set.extend(mine.into_iter().filter_map(|(_, to)| to.clone()));
            }
        }
        let all = app.collapsed.iter().chain(app.expanded.iter());
        let named = all.filter_map(|p| Some((p.clone(), called(p)?)));
        (self.of, self.named) = (of, named.collect());
    }
}

/// What the search's box says of its grammar.
const SEARCH_HELP: &str = "Words of the name, and what else an entity has to have:\n\
     tag:hazard   kind:patrol   has:light\n\
     field:speed   field:speed>3   field:to=gate\n\
     * is any text, and quotes hold what has spaces: tag:\"two words\"\n\
     Enter selects everything it finds";

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    // A search belongs to the document it was typed in. Kept across a
    // prefab's opening, "tree" hid the tree prefab's own parts: its root
    // had an arrow that opened onto nothing.
    if app.hierarchy_filter_doc != app.doc.path {
        app.hierarchy_filter_doc = app.doc.path.clone();
        app.hierarchy_filter.clear();
        app.hierarchy_revealed = None;
    }
    // The selection is shown wherever it was made (a click in a view, the
    // palette, a budget's reason): the groups above it open and its row
    // scrolls into view, as Unity's Hierarchy follows the Scene view. Once
    // per selection: a group closed by hand afterwards stays closed.
    let reveal = app
        .doc
        .sel
        .active()
        .cloned()
        .filter(|s| app.hierarchy_revealed.as_ref() != Some(s));
    if let Some(sel) = &reveal {
        app.open_ancestors(sel);
    }
    // One try per selection, whether or not its row is drawn (the search
    // may hide it): a second one would reopen, on every frame, a group the
    // person closes.
    app.hierarchy_revealed = app.doc.sel.active().cloned();
    ui.horizontal(|ui| {
        let w = ui.available_width() - 34.0;
        ui.allocate_ui(Vec2::new(w, 26.0), |ui| {
            let r = theme::search_box(ui, &mut app.hierarchy_filter, "Search entities…");
            let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if entered && !app.hierarchy_filter.trim().is_empty() {
                app.cmds.push(Cmd::SelectMatching);
            }
            r.on_hover_text(SEARCH_HELP);
        });
        ui.menu_button(RichText::new(icon::PLUS).size(16.0), |ui| {
            create_menu(app, ui, None);
        })
        .response
        .on_hover_text("Create");
    });
    ui.add_space(6.0);

    let mut outline = std::mem::take(&mut app.outline);
    outline.follow(app);
    let searching = !app.hierarchy_filter.trim().is_empty();
    if !outline.found.is_empty() || outline.away > 0 {
        ui.horizontal(|ui| {
            let n = outline.found.len();
            let found = match outline.away {
                0 => format!("{n} found"),
                away => format!("{n} found, {away} in files put away"),
            };
            ui.label(RichText::new(found).size(12.0).color(c::TEXT_WEAK));
            if n > 0 && ui.small_button("Select All Matching").clicked() {
                app.cmds.push(Cmd::SelectMatching);
            }
        });
        ui.add_space(2.0);
    }
    let row_h = 24.0;
    let gap = ui.spacing().item_spacing.y;
    let in_sight = if app.doc.entities() <= ALL_ROWS {
        0..usize::MAX
    } else {
        let (top, clip) = (ui.cursor().min.y, ui.clip_rect());
        let row = |y: f32| ((y - top) / (row_h + gap)).max(0.0) as usize;
        row(clip.min.y - clip.height())..row(clip.max.y + clip.height()) + 1
    };
    let always = [
        reveal.clone(),
        app.renaming.as_ref().map(|(p, _)| p.clone()),
        egui::DragAndDrop::payload::<RowDrag>(ui.ctx()).map(|d| d.row.clone()),
    ];
    let always: Vec<_> = always.into_iter().flatten().collect();
    let rows = outline.rows(app, in_sight, &always);
    app.outline = outline;
    #[cfg(test)]
    {
        app.tally.rows = rows.laid.len();
    }
    if rows.all == 0 {
        if app.doc.scene.entities.is_empty() {
            theme::empty_state(
                ui,
                icon::TREE_STRUCTURE,
                "Empty scene",
                "Create something with + or Shift+A",
            );
            // A game that builds its world in code opens here with nothing
            // to show: say where the game and the other scenes are.
            if !app.doc.is_prefab() {
                let open = app.doc.path.clone();
                let others = crate::scenes::list_cached(&app.project.root)
                    .into_iter()
                    .filter(|s| *s != open)
                    .count();
                ui.vertical_centered(|ui| {
                    // (Only while it is true: the Play menu can pick the
                    // scene instead.)
                    if app.has_game && !app.play_runs_scene() {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(
                                "Play runs this project's game, not this scene: \
                                 a game can build its world in code.",
                            )
                            .size(12.0)
                            .color(c::TEXT_FAINT),
                        );
                    }
                    if others > 0 {
                        ui.add_space(8.0);
                        if ui
                            .button(format!(
                                "{}  Open Scene... ({others} in this project)",
                                icon::FOLDER_OPEN
                            ))
                            .clicked()
                        {
                            app.cmds.push(Cmd::PickScene);
                        }
                    }
                });
            }
        } else {
            let (title, why) = match &app.outline.wrong {
                Some(e) => ("Not a search", e.as_str()),
                None if app.outline.away > 0 => ("No matches", "Only in files put away"),
                None => ("No matches", "Try another name"),
            };
            theme::empty_state(ui, icon::MAGNIFYING_GLASS, title, why);
        }
    }

    let mut toggles: Vec<Vec<usize>> = Vec::new();
    let mut expand_toggle: Option<(Vec<usize>, bool)> = None;
    let mut rename_commit: Option<(Vec<usize>, String)> = None;
    let selected = app.doc.sel.active().cloned();
    // The rows laid out that are selected. (The selection can be as long as
    // the list.)
    let laid: HashSet<&[usize]> = rows.laid.iter().map(|(_, r)| r.path.as_slice()).collect();
    let extra: HashSet<&[usize]> = app
        .doc
        .sel
        .others()
        .iter()
        .filter_map(|p| laid.get(p.as_slice()).copied())
        .collect();
    // A rename whose row is not drawn (filtered out by the search) has no
    // field to end it: it is dropped below, or the field would appear and
    // take the keyboard whenever the row came back.
    let was_renaming = app.renaming.is_some();
    let mut rename_shown = false;
    // The room of `n` rows that are not laid out. (Each takes a widget id all
    // the same: a row keeps its own as the list scrolls.)
    let skip = |ui: &mut egui::Ui, n: usize| {
        if n > 0 {
            let h = n as f32 * (row_h + gap) - gap;
            ui.allocate_space(Vec2::new(ui.available_width(), h));
            ui.skip_ahead_auto_ids(n - 1);
        }
    };
    let mut next = 0;
    // (A prefab has one root.)
    let top = app.doc.is_prefab().then(|| app.doc.root().len());
    let top = top.unwrap_or(0);
    let mut landing = None;
    for (at, row) in &rows.laid {
        skip(ui, at - next);
        next = at + 1;
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), row_h),
            Sense::click_and_drag(),
        );
        if let Some(whose) = row.file {
            file_header(app, ui, row, whose, rect);
            continue;
        }
        let gone = row.part == Some(State::Gone);
        let is_sel = selected.as_ref() == Some(&row.path) || extra.contains(row.path.as_slice());
        if reveal.as_ref() == Some(&row.path) {
            ui.scroll_to_rect(rect, None);
        }
        // Painted by hand below: tell accessibility (screen readers, the
        // kittest UI tests) what the row is.
        let label = match row.part {
            None => row.name.clone(),
            Some(State::Same) => format!("{}, a part", row.name),
            Some(State::Changed) => format!("{}, a part changed here", row.name),
            Some(State::Added) => format!("{}, added here", row.name),
            Some(State::Gone) => format!("{}, removed here", row.name),
        };
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_sel, &label)
        });
        let id = ui.id().with(("row", &row.path, gone, &row.name));
        let t_sel = ui
            .ctx()
            .animate_bool_with_time(id.with("sel"), is_sel, 0.15);
        let t_hov = ui
            .ctx()
            .animate_bool_with_time(id.with("hov"), resp.hovered(), 0.1);
        let painter = ui.painter().clone();
        if t_sel > 0.0 || t_hov > 0.0 {
            let bg = theme::mix(c::BG3.gamma_multiply(t_hov), c::ACCENT_SOFT, t_sel);
            painter.rect_filled(rect, CornerRadius::same(5), bg);
        }
        if t_sel > 0.0 {
            painter.rect_filled(
                Rect::from_min_size(
                    rect.min + Vec2::new(0.0, 4.0),
                    Vec2::new(3.0, rect.height() - 8.0),
                ),
                CornerRadius::same(2),
                c::ACCENT.gamma_multiply(t_sel),
            );
        }
        // Rows go under this one, or on the edge between it and the next.
        let mut place = None;
        if let Some(drag) = resp.dnd_hover_payload::<RowDrag>()
            && let Some(at_pointer) = ui.ctx().pointer_latest_pos()
        {
            let part = (at_pointer.y - rect.min.y) / rect.height();
            let level = ((at_pointer.x - rect.min.x - LEFT) / STEP).max(0.0) as usize;
            let edge = match part {
                p if p < 0.25 => Some((*at, rect.min.y - gap * 0.5)),
                p if p > 0.75 => Some((at + 1, rect.max.y + gap * 0.5)),
                _ => None,
            };
            let to = match edge {
                Some((line, y)) => {
                    let edge = app.outline.edge(line, level, top);
                    edge.map(|(to, level)| (to, Some((level, y))))
                }
                None if gone => None,
                None => {
                    let place = Place {
                        parent: Some(row.path.clone()),
                        at: usize::MAX,
                        file: None,
                    };
                    Some((place, None))
                }
            };
            place = to.map(|(to, line)| (drag.fits(&to), to, line));
            if place.as_ref().is_none_or(|(fits, ..)| !fits) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::NoDrop);
            }
            if let Some((true, _, Some((level, y)))) = &place {
                let x = rect.min.x + LEFT + *level as f32 * STEP;
                landing = Some((Pos2::new(x, *y), rect.max.x));
            }
        }
        // Drop target highlight: a material goes on a model, the others on
        // any row.
        let over = matches!(place, Some((true, _, None)))
            || (resp.dnd_hover_payload::<AssetPayload>()).is_some_and(|p| match *p {
                // (A part takes one by being opened: what is wrong with it is
                // said when it is dropped.)
                AssetPayload::Material(_) if row.part.is_none() => {
                    let platform = app.scene_view.target();
                    let on = crate::dress::Target::row(&app.doc.scene, &row.path, platform);
                    crate::dress::check(&app.doc.scene, &app.lib, &on).is_ok()
                }
                _ => true,
            });
        if !gone && over {
            painter.rect_stroke(
                rect,
                CornerRadius::same(5),
                Stroke::new(1.5, c::ACCENT),
                egui::StrokeKind::Inside,
            );
        }

        let x0 = rect.min.x + LEFT - 20.0 + row.depth as f32 * STEP;
        let cy = rect.center().y;
        // Expander caret.
        // (What is in the prefab of a part is that prefab's.)
        if row.has_children {
            let instance = row.prefab.is_some() && row.part.is_none();
            let open = if instance {
                app.expanded.contains(&row.path)
            } else {
                !app.collapsed.contains(&row.path) || searching
            };
            let caret = Rect::from_center_size(Pos2::new(x0 + 6.0, cy), Vec2::splat(16.0));
            let cresp = ui.interact(caret, id.with("caret"), Sense::click());
            painter.text(
                caret.center(),
                egui::Align2::CENTER_CENTER,
                if open {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                },
                egui::FontId::proportional(11.0),
                if cresp.hovered() {
                    Color32::WHITE
                } else {
                    c::TEXT_FAINT
                },
            );
            if cresp.clicked() {
                expand_toggle = Some((row.path.clone(), instance));
            }
        }
        let alpha = if row.visible && !row.above { 1.0 } else { 0.4 };
        painter.text(
            Pos2::new(x0 + 20.0, cy),
            egui::Align2::LEFT_CENTER,
            row.glyph,
            egui::FontId::proportional(14.0),
            row.color.gamma_multiply(alpha),
        );

        let renaming = app
            .renaming
            .as_ref()
            .filter(|(p, _)| *p == row.path && !gone)
            .is_some();
        let text_x = x0 + 40.0;
        if renaming {
            rename_shown = true;
            let edit_rect = Rect::from_min_max(
                Pos2::new(text_x - 4.0, rect.min.y + 2.0),
                Pos2::new(rect.max.x - 30.0, rect.max.y - 2.0),
            );
            let (_, buf) = app.renaming.as_mut().unwrap();
            let r = ui.put(
                edit_rect,
                egui::TextEdit::singleline(buf).margin(Vec2::new(4.0, 1.0)),
            );
            // Enter, Esc and a click elsewhere end the rename by dropping
            // the field's focus. (Asked for on every frame, the focus came
            // back before `lost_focus` read it: the rename never ended.)
            if r.lost_focus() {
                // The key that ended it is the field's: Esc must not go on
                // to deselect the entity being renamed.
                let cancel = ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                });
                if !cancel {
                    rename_commit = Some((row.path.clone(), buf.clone()));
                }
                app.renaming = None;
            } else if !r.has_focus() {
                // The field's first frame: the keyboard is its own, with
                // the whole name selected, as Unity's rename starts.
                r.request_focus();
                if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), r.id) {
                    use egui::text::{CCursor, CCursorRange};
                    let all = CCursorRange::two(CCursor::new(0), CCursor::new(buf.chars().count()));
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), r.id);
                }
            }
        } else {
            let color = match row.part {
                _ if is_sel => Color32::WHITE,
                Some(State::Same) => c::PREFAB.gamma_multiply(0.75 * alpha),
                Some(State::Changed) => c::TEXT.gamma_multiply(alpha),
                Some(State::Added) => c::OK.gamma_multiply(alpha),
                Some(State::Gone) => c::TEXT_FAINT,
                None => c::TEXT.gamma_multiply(alpha),
            };
            let clip = Rect::from_min_max(
                Pos2::new(text_x, rect.min.y),
                Pos2::new(rect.max.x - 46.0, rect.max.y),
            );
            let font = if row.part.is_some() {
                egui::FontId::proportional(12.5)
            } else {
                egui::FontId::proportional(13.5)
            };
            let drawn = painter.with_clip_rect(clip).text(
                Pos2::new(text_x, cy),
                egui::Align2::LEFT_CENTER,
                &row.name,
                font,
                color,
            );
            if gone {
                painter.hline(drawn.x_range(), cy, Stroke::new(1.0, color));
            }
        }

        if gone {
            let back = Rect::from_center_size(Pos2::new(rect.max.x - 14.0, cy), Vec2::splat(18.0));
            let r = ui.interact(back, id.with("back"), Sense::click());
            let put_back = format!("Put {} back", row.name);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &put_back));
            let color = if r.hovered() {
                Color32::WHITE
            } else {
                c::TEXT_FAINT
            };
            let font = egui::FontId::proportional(13.0);
            let glyph = icon::ARROW_COUNTER_CLOCKWISE;
            painter.text(
                back.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                font,
                color,
            );
            let mut put = r.on_hover_text(&put_back).clicked();
            resp.context_menu(|ui| put |= ui.button(&put_back).clicked());
            if put && let Some((instance, up)) = split(&row.path) {
                let up = &up[..up.len() - 1];
                app.cmds.push(Cmd::PutBack {
                    instance: instance.to_vec(),
                    under: up.to_vec(),
                    name: row.name.clone(),
                });
            }
            if resp.clicked()
                && let Some((instance, _)) = split(&row.path)
            {
                app.cmds.push(Cmd::Select(Some(instance.to_vec())));
            }
            continue;
        }

        // Right side: prefab badge + visibility eye.
        {
            let eye = Rect::from_center_size(Pos2::new(rect.max.x - 14.0, cy), Vec2::splat(18.0));
            let show_eye = resp.hovered() || !row.visible || ui.rect_contains_pointer(eye);
            if show_eye {
                let er = ui.interact(eye, id.with("eye"), Sense::click());
                let does = if row.visible { "Hide" } else { "Show" };
                let does = format!("{does} {}", row.name);
                er.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &does));
                painter.text(
                    eye.center(),
                    egui::Align2::CENTER_CENTER,
                    if row.visible {
                        icon::EYE
                    } else {
                        icon::EYE_SLASH
                    },
                    egui::FontId::proportional(13.0),
                    if er.hovered() {
                        Color32::WHITE
                    } else {
                        c::TEXT_FAINT
                    },
                );
                if er.clicked() {
                    toggles.push(row.path.clone());
                }
            }
            let badge = match row.part {
                Some(State::Changed) => Some((icon::PENCIL_SIMPLE, c::TEXT_WEAK)),
                Some(State::Added) => Some((icon::PLUS, c::OK)),
                _ if row.prefab.is_some() => Some((icon::LINK, c::PREFAB.gamma_multiply(0.8))),
                _ => None,
            };
            if let Some((glyph, color)) = badge {
                painter.text(
                    Pos2::new(rect.max.x - 34.0, cy),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    egui::FontId::proportional(12.0),
                    color,
                );
            }
        }

        if let Some(drag) = theme::dropped::<RowDrag>(&resp)
            && let Some((_, to, _)) = place
            && to.parent.as_ref() != Some(&drag.row)
        {
            let paths = drag.paths.clone();
            app.cmds.push(match to.file {
                Some(whose) => Cmd::MoveInFile {
                    paths,
                    at: to.at,
                    whose,
                },
                None => Cmd::Move {
                    paths,
                    to: to.parent,
                    at: to.at,
                },
            });
        }
        if resp.clicked() {
            let held = ui.input(|i| i.modifiers);
            let from = selected.as_deref().filter(|_| held.shift);
            let range = from.and_then(|from| app.outline.between(from, &row.path));
            app.cmds.push(match range {
                Some(mut range) => {
                    if held.command {
                        let known: HashSet<Vec<usize>> = range.iter().cloned().collect();
                        let more = app.doc.selection().into_iter();
                        range.extend(more.filter(|p| !known.contains(p)));
                    }
                    Cmd::SelectMany(range)
                }
                None if held.command => Cmd::ToggleSelect(row.path.clone()),
                None => Cmd::Select(Some(row.path.clone())),
            });
        }
        if resp.double_clicked() {
            app.start_rename(&row.path);
        }
        if resp.drag_started() {
            // The whole selection goes when the row is in it.
            let paths = match is_sel {
                true => top_level(&app.doc.selection()),
                false => vec![row.path.clone()],
            };
            let row = row.path.clone();
            resp.dnd_set_drag_payload(RowDrag { row, paths });
        }
        if let Some(p) = crate::theme::dropped::<AssetPayload>(&resp) {
            // Asset dropped on a row: create it as a child.
            app.cmds
                .push(Cmd::AddAssetUnder((*p).clone(), row.path.clone()));
        }
        let (path, part) = (row.path.clone(), row.part);
        let prefab = row.prefab.clone();
        resp.context_menu(|ui| {
            context_menu(app, ui, &path, prefab.as_deref(), part);
        });
    }

    skip(ui, rows.all - next);
    // The line between two rows starts at the level it is of.
    if let Some((at, right)) = landing {
        let painter = ui.painter();
        let line = Stroke::new(2.0, c::ACCENT);
        painter.line_segment([at + Vec2::new(4.0, 0.0), Pos2::new(right, at.y)], line);
        painter.circle_stroke(at, 4.0, line);
    }
    if let Some(drag) = egui::DragAndDrop::payload::<RowDrag>(ui.ctx())
        && drag.paths.len() > 1
        && let Some(at) = ui.ctx().pointer_latest_pos()
    {
        let layer = egui::LayerId::new(egui::Order::Tooltip, ui.id().with("dragged"));
        let painter = ui.ctx().layer_painter(layer);
        let text = format!("{} entities", drag.paths.len());
        let font = egui::FontId::proportional(12.0);
        let text = painter.layout_no_wrap(text, font, Color32::WHITE);
        let at = at + Vec2::new(14.0, 10.0);
        let back = Rect::from_min_size(at, text.size()).expand2(Vec2::new(6.0, 3.0));
        painter.rect_filled(back, CornerRadius::same(5), c::ACCENT_SOFT);
        painter.galley(at, text, Color32::WHITE);
    }

    // Empty area: drop to unparent, click to deselect.
    let rest = ui.available_rect_before_wrap();
    let rest = Rect::from_min_size(rest.min, Vec2::new(rest.width(), rest.height().max(40.0)));
    let resp = ui.interact(rest, ui.id().with("hier-empty"), Sense::click());
    if top == 0 && resp.dnd_hover_payload::<RowDrag>().is_some() {
        ui.painter().rect_stroke(
            rest.shrink(2.0),
            CornerRadius::same(6),
            Stroke::new(1.0, c::ACCENT.gamma_multiply(0.6)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rest.center_top() + Vec2::new(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            "Drop here to move to the root",
            egui::FontId::proportional(12.0),
            c::TEXT_WEAK,
        );
    }
    if let Some(drag) = theme::dropped::<RowDrag>(&resp) {
        app.cmds.push(Cmd::Move {
            paths: drag.paths.clone(),
            to: None,
            at: usize::MAX,
        });
    }
    if resp.clicked() {
        app.cmds.push(Cmd::Select(None));
    }
    resp.context_menu(|ui| create_menu(app, ui, None));

    for p in toggles {
        app.edit_at(&p, |e| e.visible = !e.visible);
    }
    match expand_toggle {
        Some((p, true)) if !app.expanded.remove(&p) => {
            app.expanded.insert(p);
        }
        Some((p, false)) if !app.collapsed.remove(&p) => {
            app.collapsed.insert(p);
        }
        _ => {}
    }
    if was_renaming && !rename_shown {
        app.renaming = None;
    }
    if let Some((p, name)) = rename_commit
        && !name.trim().is_empty()
    {
        app.edit_at(&p, |e| e.name = name.trim().to_string());
    }
}

fn context_menu(
    app: &mut App,
    ui: &mut egui::Ui,
    path: &[usize],
    prefab: Option<&str>,
    part: Option<State>,
) {
    ui.set_min_width(200.0);
    // (A part of the prefab has its name, and is what it is there.)
    let own = part.is_none_or(|p| p == State::Added);
    let rename = egui::Button::new(format!("{}  Rename", icon::PENCIL_SIMPLE));
    if ui.add_enabled(own, rename).clicked() {
        app.start_rename(path);
    }
    // On a row of the selection they do it to all of it.
    let of_all = app.doc.sel.iter().any(|p| p == path);
    let and_select = || (!of_all).then(|| Cmd::Select(Some(path.to_vec())));
    if ui.button(format!("{}  Duplicate", icon::COPY)).clicked() {
        app.cmds.push(match of_all {
            true => Cmd::DuplicateSelection,
            false => Cmd::Duplicate(path.to_vec()),
        });
    }
    if ui
        .button(format!("{}  Duplicate in Place", icon::COPY_SIMPLE))
        .clicked()
    {
        app.cmds.extend(and_select());
        app.cmds.push(Cmd::DuplicateInPlace);
    }
    if ui
        .button(format!("{}  Select Children", icon::TREE_STRUCTURE))
        .clicked()
    {
        app.cmds.extend(and_select());
        app.cmds.push(Cmd::SelectChildren);
    }
    if ui
        .button(format!("{}  Frame in view", icon::CROSSHAIR))
        .clicked()
    {
        app.cmds.push(Cmd::Focus(path.to_vec()));
    }
    if ui.button(format!("{}  Copy as RON", icon::CODE)).clicked() {
        app.cmds.push(match of_all {
            true => Cmd::CopySelection,
            false => Cmd::Copy(path.to_vec()),
        });
    }
    ui.menu_button(format!("{}  Create child", icon::PLUS), |ui| {
        create_menu(app, ui, Some(path.to_vec()));
    });
    ui.separator();
    match prefab {
        Some(p) => {
            if ui
                .button(format!("{}  Edit prefab", icon::PENCIL_SIMPLE))
                .clicked()
            {
                app.cmds.push(Cmd::EditPrefab(p.to_string()));
            }
            let unpack = egui::Button::new(format!("{}  Unpack (make real)", icon::LINK_BREAK));
            if ui.add_enabled(own, unpack).clicked() {
                app.cmds.push(Cmd::Unpack(path.to_vec()));
            }
            let variant = egui::Button::new(format!("{}  Create variant…", icon::GIT_BRANCH));
            let whole = !(app.doc.is_variant() && path == [0]);
            if ui.add_enabled(own && whole, variant).clicked() {
                let of = crate::app::VariantOf::Instance(path.to_vec());
                app.cmds.push(Cmd::Open(Dialog::make_variant(of, p)));
            }
        }
        None => {
            let make = egui::Button::new(format!("{}  Create prefab from this…", icon::PACKAGE));
            if ui.add_enabled(own, make).clicked() {
                let name = app.name_at(path).unwrap_or_default();
                app.cmds
                    .push(Cmd::Open(Dialog::make_prefab(path.to_vec(), &name)));
            }
        }
    }
    let replace = egui::Button::new(format!("{}  Replace with prefab…", icon::SWAP));
    if ui.add_enabled(own, replace).clicked() {
        app.cmds.push(Cmd::Open(Dialog::replace_with(match of_all {
            true => app.doc.selection(),
            false => vec![path.to_vec()],
        })));
    }
    if path.len() > 1
        && ui
            .button(format!("{}  Move to root", icon::ARROW_U_UP_LEFT))
            .clicked()
    {
        app.cmds.push(Cmd::Reparent {
            from: path.to_vec(),
            to: None,
        });
    }
    if !app.doc.scene.parts.is_empty() {
        ui.menu_button(format!("{}  Move to file", icon::FILE), |ui| {
            let here = app.doc.whose(path);
            for whose in 0..=app.doc.scene.parts.len() {
                let name = file_name(app, whose);
                let other = whose != here || path.len() > 1;
                if ui.add_enabled(other, egui::Button::new(name)).clicked() {
                    app.cmds.push(Cmd::MoveToFile(moved_with(app, path), whose));
                }
            }
        });
    }
    ui.separator();
    if ui
        .button(RichText::new(format!("{}  Delete", icon::TRASH)).color(c::ERROR))
        .clicked()
    {
        app.cmds.push(match of_all {
            true => Cmd::DeleteSelection,
            false => Cmd::Delete(path.to_vec()),
        });
    }
}

/// What a level's file is called in it.
fn file_name(app: &App, whose: usize) -> String {
    let scene = &app.doc.scene;
    let part = whose.checked_sub(1).and_then(|i| scene.parts.get(i));
    part.unwrap_or(&scene.name).clone()
}

/// What goes along when the row at `path` goes to a file: the selection it is
/// in, or it alone.
fn moved_with(app: &App, path: &[usize]) -> Vec<Vec<usize>> {
    match app.doc.sel.iter().any(|p| p == path) {
        true => top_level(&app.doc.selection()),
        false => vec![path.to_vec()],
    }
}

/// The row of one of the level's files (issue #337).
fn file_header(app: &mut App, ui: &mut egui::Ui, row: &Row, whose: usize, rect: Rect) {
    let part = whose.checked_sub(1);
    let active = usize::from(app.doc.active_part()) == whose;
    let broken = part.and_then(|i| app.doc.part_out(i));
    // (Beside its eye, which is a button of its own.)
    let eye = part.filter(|_| broken.is_none());
    let mut head = rect;
    head.max.x -= if eye.is_some() { 26.0 } else { 0.0 };
    let id = ui.id().with(("file", whose));
    let resp = ui.interact(head, id, Sense::click_and_drag());
    let label = format!("File {}", row.name);
    resp.widget_info(|| {
        let kind = egui::WidgetType::SelectableLabel;
        egui::WidgetInfo::selected(kind, true, active, &label)
    });
    let painter = ui.painter().clone();
    let bg = if resp.hovered() { c::BG3 } else { c::BG2 };
    painter.rect_filled(rect, CornerRadius::same(5), bg);
    let over = resp.dnd_hover_payload::<RowDrag>().is_some();
    if over {
        painter.rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.5, c::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let cy = rect.center().y;
    let text = |x: f32, s: &str, size: f32, color| {
        let font = egui::FontId::proportional(size);
        painter.text(Pos2::new(x, cy), egui::Align2::LEFT_CENTER, s, font, color)
    };
    let x0 = rect.min.x + 6.0;
    if row.has_children {
        let caret = Rect::from_center_size(Pos2::new(x0 + 6.0, cy), Vec2::splat(16.0));
        let r = ui.interact(caret, id.with("caret"), Sense::click());
        let open = !app.collapsed.contains(&row.path) || !app.hierarchy_filter.is_empty();
        let glyph = if open {
            icon::CARET_DOWN
        } else {
            icon::CARET_RIGHT
        };
        text(x0, glyph, 11.0, c::TEXT_FAINT);
        if r.clicked() && !app.collapsed.remove(&row.path) {
            app.collapsed.insert(row.path.clone());
        }
    }
    let (glyph, color) = match (&broken, active) {
        (Some(_), _) => (icon::WARNING, c::ERROR),
        (None, true) => (icon::FILE_PLUS, c::ACCENT),
        (None, false) => (icon::FILE, c::TEXT_WEAK),
    };
    text(x0 + 20.0, glyph, 14.0, color);
    let color = match row.visible {
        true if active => Color32::WHITE,
        true => c::TEXT,
        false => c::TEXT_FAINT,
    };
    let clip = Rect::from_min_max(rect.min, Pos2::new(rect.max.x - 30.0, rect.max.y));
    let font = egui::FontId::new(13.5, theme::bold());
    painter.with_clip_rect(clip).text(
        Pos2::new(x0 + 40.0, cy),
        egui::Align2::LEFT_CENTER,
        &row.name,
        font,
        color,
    );
    if let Some(i) = eye {
        let eye = Rect::from_center_size(Pos2::new(rect.max.x - 14.0, cy), Vec2::splat(18.0));
        let r = ui.interact(eye, id.with("eye"), Sense::click());
        let (glyph, verb) = match row.visible {
            true => (icon::EYE, "Put away"),
            false => (icon::EYE_SLASH, "Bring back"),
        };
        r.widget_info(|| {
            let name = format!("{verb} {}", row.name);
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
        });
        let color = if r.hovered() {
            Color32::WHITE
        } else {
            c::TEXT_FAINT
        };
        text(eye.min.x + 2.0, glyph, 13.0, color);
        if r.clicked() {
            app.cmds.push(Cmd::PutAway(i, row.visible));
        }
        r.on_hover_text(
            "Hides it while you work on another part. It stays in memory, and is saved, played \
             and exported with the others",
        );
    }
    if let Some(drag) = theme::dropped::<RowDrag>(&resp) {
        app.cmds.push(Cmd::MoveToFile(drag.paths.clone(), whose));
    }
    if resp.clicked() && broken.is_none() && row.visible {
        app.cmds.push(Cmd::ActiveFile(whose));
    }
    let file = match part {
        Some(i) => app.doc.part_file(i),
        None => Some(app.doc.path.clone()),
    };
    let file = file.unwrap_or_default();
    resp.context_menu(|ui| {
        ui.set_min_width(220.0);
        let mut item = |on: bool, glyph: &str, text: &str, cmd: Cmd| {
            let button = egui::Button::new(format!("{glyph}  {text}"));
            if ui.add_enabled(on, button).clicked() {
                app.cmds.push(cmd);
            }
        };
        let add = Cmd::Open(Dialog::new_part());
        let here = !active && broken.is_none() && row.visible;
        item(
            here,
            icon::FILE_PLUS,
            "New entities go here",
            Cmd::ActiveFile(whose),
        );
        if let Some(i) = part {
            let (glyph, text) = match row.visible {
                true => (icon::EYE_SLASH, "Put away"),
                false => (icon::EYE, "Bring back"),
            };
            item(broken.is_none(), glyph, text, Cmd::PutAway(i, row.visible));
            // (Once it has been saved.)
            item(
                file.is_file(),
                icon::FOLDER_OPEN,
                "Open by itself",
                Cmd::OpenScene(file.clone()),
            );
        }
        item(true, icon::PLUS, "Add a file to the level…", add);
        if let Some(i) = part {
            let text = "Remove from the level (its file stays)";
            item(true, icon::LINK_BREAK, text, Cmd::RemovePart(i));
        }
    });
    let hover = match &broken {
        Some(why) => why.clone(),
        None if active => format!("{}\nNew entities go in this file", file.display()),
        None => format!("{}\nClick: new entities go in this file", file.display()),
    };
    resp.clone().on_hover_text(hover);
}

/// Palette of pleasant placeholder colors, cycled per new fake object.
pub const PROXY_COLORS: [[u8; 4]; 6] = [
    [228, 120, 92, 255],
    [96, 176, 236, 255],
    [130, 210, 120, 255],
    [240, 196, 90, 255],
    [180, 136, 236, 255],
    [220, 222, 228, 255],
];

/// A new light 2.5 m above `floor`; a spot looks down.
pub fn new_light(spot: bool, floor: [f32; 3]) -> Entity {
    let up = [floor[0], floor[1] + 2.5, floor[2]];
    let mut e = Entity::new(if spot { "spot light" } else { "point light" }).at(up);
    e.light = Some(if spot {
        e.transform.rot = [90.0, 0.0, 0.0];
        trino_scene::LightComponent::spot()
    } else {
        trino_scene::LightComponent::default()
    });
    e
}

/// An entity that plays the effect `particles/<name>` (issue #339).
pub fn new_effect(name: &str, at: [f32; 3]) -> Entity {
    // (Its folder is the effect's: a `/` in a name is a level of the tree.)
    let mut e = Entity::new(name.rsplit('/').next().unwrap_or(name)).at(at);
    e.particles = Some(trino_scene::ParticlesComponent::new(format!(
        "particles/{name}"
    )));
    e
}

/// A camera at a person's eye height over `floor` (issue #339).
pub fn new_camera(floor: [f32; 3]) -> Entity {
    let mut e = Entity::new("camera").at([floor[0], floor[1] + 1.6, floor[2]]);
    e.camera = Some(trino_scene::CameraComponent::default());
    e
}

/// The Create menu (main menu, hierarchy "+", context menus).
pub fn create_menu(app: &mut App, ui: &mut egui::Ui, parent: Option<Vec<usize>>) {
    ui.set_min_width(210.0);
    if ui.button(format!("{}  Empty", icon::MAP_PIN)).clicked() {
        app.cmds.push(Cmd::Create {
            parent: parent.clone(),
            entity: Box::new(Entity::new("empty").at(at(app))),
        });
    }
    if ui
        .button(format!("{}  Spawn point", icon::PERSON))
        .clicked()
    {
        let mut e = Entity::new("spawn").at(at(app));
        e.tags.push("spawn".into());
        app.cmds.push(Cmd::Create {
            parent: parent.clone(),
            entity: Box::new(e),
        });
    }
    ui.menu_button(format!("{}  Light", icon::LIGHTBULB), |ui| {
        for (name, spot) in [("Point light", false), ("Spot light", true)] {
            if ui.button(name).clicked() {
                app.cmds.push(Cmd::Create {
                    parent: parent.clone(),
                    entity: Box::new(new_light(spot, at(app))),
                });
            }
        }
    });
    if ui
        .button(format!("{}  Camera", icon::VIDEO_CAMERA))
        .on_hover_text("Another view of the scene, for the game to look through")
        .clicked()
    {
        app.cmds.push(Cmd::Create {
            parent: parent.clone(),
            entity: Box::new(new_camera(at(app))),
        });
    }
    ui.menu_button(format!("{}  Particle effect", icon::SPARKLE), |ui| {
        if app.particles.is_empty() {
            ui.label(
                RichText::new("None yet: Assets › Particles › +")
                    .size(11.5)
                    .color(c::TEXT_FAINT),
            );
        }
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for name in app.particles.keys() {
                    if ui.button(name).clicked() {
                        app.cmds.push(Cmd::Create {
                            parent: parent.clone(),
                            entity: Box::new(new_effect(name, at(app))),
                        });
                    }
                }
            });
    });
    ui.separator();
    ui.menu_button(format!("{}  Fake object", icon::GHOST), |ui| {
        ui.label(
            RichText::new("Placeholder meshes — swap for real art later")
                .size(11.5)
                .color(c::TEXT_FAINT),
        );
        for (i, shape) in Shape::all_defaults().into_iter().enumerate() {
            let glyph = shape_glyph(&shape);
            if ui
                .button(format!("{glyph}  {}", capitalize(shape.kind())))
                .clicked()
            {
                let name = app.project.unique_model_name(shape.kind());
                let prim = Primitive {
                    color: PROXY_COLORS[(app.project.models.len() + i) % PROXY_COLORS.len()],
                    shape,
                    ..Primitive::default()
                };
                app.cmds.push(Cmd::CreateProxy(name, prim, true));
            }
        }
        ui.separator();
        if ui
            .button(format!("{}  Custom…  (Shift+A)", icon::SLIDERS_HORIZONTAL))
            .clicked()
        {
            app.cmds.push(Cmd::Open(Dialog::fake_object(&app.project)));
        }
    });
    ui.menu_button(format!("{}  Model", icon::CUBE), |ui| {
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for m in app.project.models.values() {
                    let glyph = if m.is_proxy() {
                        icon::GHOST
                    } else {
                        icon::CUBE
                    };
                    if ui.button(format!("{glyph}  {}", m.name)).clicked() {
                        let mut e = Entity::new(m.name.clone())
                            .with_model(trino_scene::ModelComponent::new(m.logical.clone()));
                        e.transform.pos = at(app);
                        app.cmds.push(Cmd::Create {
                            parent: parent.clone(),
                            entity: Box::new(e),
                        });
                    }
                }
            });
    });
    ui.menu_button(format!("{}  Prefab", icon::PACKAGE), |ui| {
        if app.lib.prefabs.is_empty() {
            ui.label(
                RichText::new("No prefabs yet — right-click an entity › Create prefab")
                    .color(c::TEXT_FAINT),
            );
        }
        for l in app.lib.prefabs.keys() {
            if ui.button(format!("{}  {l}", icon::PACKAGE)).clicked() {
                let mut e = Entity::new(l.rsplit('/').next().unwrap_or("prefab")).at(at(app));
                e.prefab = Some(PrefabInstance::new(l.clone()));
                app.cmds.push(Cmd::Create {
                    parent: parent.clone(),
                    entity: Box::new(e),
                });
            }
        }
    });
    ui.menu_button(format!("{}  Sprite (2D)", icon::IMAGE), |ui| {
        for s in app.project.sprites.values() {
            if ui
                .button(format!("{}  {}", icon::IMAGE, s.logical))
                .clicked()
            {
                let mut e = Entity::new(s.logical.rsplit('/').next().unwrap_or("sprite"));
                e.sprite = Some(trino_scene::SpriteComponent::new(s.logical.clone()));
                e.transform.pos = [144.0, 104.0, 0.0];
                app.cmds.push(Cmd::Create {
                    parent: parent.clone(),
                    entity: Box::new(e),
                });
            }
        }
    });
    ui.separator();
    if ui.button(format!("{}  Material…", icon::PALETTE)).clicked() {
        app.cmds.push(Cmd::Open(Dialog::new_material("")));
    }
    if parent.is_none() && !app.doc.is_prefab() {
        let r = ui.button(format!("{}  Another file of the level…", icon::FILE_PLUS));
        let r = r.on_hover_text("A level can be several scene files, edited together");
        if r.clicked() {
            app.cmds.push(Cmd::Open(Dialog::new_part()));
        }
    }
}

fn at(app: &App) -> [f32; 3] {
    let t = app.scene_view.cam.target;
    [(t.x * 2.0).round() / 2.0, 0.0, (t.z * 2.0).round() / 2.0]
}

pub fn shape_glyph(shape: &Shape) -> &'static str {
    match shape {
        Shape::Box { .. } => icon::CUBE,
        Shape::Sphere { .. } => icon::SPHERE,
        Shape::Cylinder { .. } => icon::CYLINDER,
        Shape::Cone { .. } => icon::TRIANGLE,
        Shape::Capsule { .. } => icon::PILL,
        Shape::Plane { .. } => icon::SQUARE,
        Shape::Ramp { .. } => icon::STAIRS,
        Shape::Torus { .. } => icon::CIRCLE,
    }
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use trino_scene::clip::{Clip, Refs};
    use trino_scene::{Library, Scene};

    use super::*;

    /// `a(a0 a1(x(y)) a2) b(b0) c(c0) d(d0)`, `c` closed and `d` an instance
    /// with two parts in sight.
    fn scene() -> Scene {
        fn with(name: &str, children: Vec<Entity>) -> Entity {
            let mut e = Entity::new(name);
            e.children = children;
            e
        }
        let one = |name: &str| with(name, Vec::new());
        let x = with("x", vec![one("y")]);
        let a = vec![one("a0"), with("a1", vec![x]), one("a2")];
        let mut s = Scene::new("s");
        s.entities = vec![
            with("a", a),
            with("b", vec![one("b0")]),
            with("c", vec![one("c0")]),
            one("d"),
        ];
        s
    }

    fn outline(s: &Scene) -> Outline {
        let mut o = Outline::default();
        s.walk(|path, e| {
            if e.name == "c0" {
                return;
            }
            o.lines.push(Line {
                path: path.to_vec(),
                depth: path.len() - 1,
                part: None,
                above: false,
                file: None,
            });
            // (An instance of `p`, which has a `q`.)
            let parts: &[(&str, &[usize])] = &[("p", &[PARTS]), ("q", &[PARTS, 0])];
            for (name, at) in parts.iter().filter(|_| e.name == "d") {
                o.lines.push(Line {
                    path: [path, at].concat(),
                    depth: path.len() + at.len() - 1,
                    part: Some(Part {
                        name: name.to_string(),
                        glyph: "",
                        visible: true,
                        has_children: false,
                        prefab: None,
                        state: State::Same,
                    }),
                    above: false,
                    file: None,
                });
            }
        });
        o
    }

    /// What is dropped on an edge has its row there, at the level the line
    /// says, whichever edge and level are pointed at.
    #[test]
    fn what_is_dropped_on_an_edge_comes_out_there() {
        let s = scene();
        let lines = outline(&s).lines.len();
        let mut levels = 0;
        for at in 0..=lines {
            let mut seen = HashSet::new();
            for pointed in 0..6 {
                let Some((place, level)) = outline(&s).edge(at, pointed, 0) else {
                    // Between `d` and its parts.
                    assert_eq!(at + 2, lines, "edge {at}");
                    continue;
                };
                // Among the parts: the instance adds it there.
                if let Some((instance, _)) = place.parent.as_deref().and_then(split) {
                    assert!(instance == [3] && at + 1 >= lines, "edge {at}");
                    continue;
                }
                let mut after = s.clone();
                let new = Clip {
                    entities: vec![Entity::new("new")],
                    from: vec!["new".into()],
                };
                let (parent, lib) = (place.parent.as_deref(), Library::default());
                let put = new
                    .paste(&mut after, parent, place.at, Refs::Scene, &lib)
                    .expect("its parent");
                let after = outline(&after);
                assert_eq!(after.row_of(&put[0]), Some(at), "edge {at}, {pointed}");
                assert_eq!(after.lines[at].depth, level, "edge {at}, {pointed}");
                seen.insert(level);
            }
            levels += seen.len();
            // As near to the one pointed at as there is.
            if let Some((_, level)) = outline(&s).edge(at, 1, 0).filter(|_| at + 1 != lines) {
                let near = seen.iter().map(|l| l.abs_diff(1)).min();
                assert_eq!(near, Some(level.abs_diff(1)));
            }
        }
        // One at each edge but two; under `y` two groups end, one under `a2`, one
        // under `b0` and one under the parts of `d`.
        assert_eq!(levels, lines + 1 - 2 + 2 + 1 + 1 + 1);
    }

    /// In a prefab nothing goes over the root, nor after it.
    #[test]
    fn a_prefab_has_no_edge_beside_its_root() {
        let mut s = scene();
        s.entities.truncate(1);
        let o = outline(&s);
        assert!(o.edge(0, 0, 1).is_none());
        for at in 1..=o.lines.len() {
            let (place, level) = o.edge(at, 0, 1).unwrap();
            assert!(level > 0 && place.parent.is_some());
        }
        s.entities[0].children.clear();
        assert!(outline(&s).edge(1, 0, 1).is_none());
    }

    /// From one row to another, upward too, the first asked for in front.
    #[test]
    fn a_range_starts_with_the_first_row() {
        let o = outline(&scene());
        let between = |a: &[usize], b: &[usize]| o.between(a, b);
        let down = between(&[0, 1], &[1]).unwrap();
        let want: Vec<Vec<usize>> = vec![
            vec![0, 1],
            vec![0, 1, 0],
            vec![0, 1, 0, 0],
            vec![0, 2],
            vec![1],
        ];
        assert_eq!(down, want);
        let up = between(&[1], &[0, 1]).unwrap();
        assert_eq!((up.len(), &up[0]), (5, &vec![1]));
        assert_eq!(up[1..], want[..4]);
        // One with no row, and an instance with its parts.
        assert!(between(&[2, 0], &[1]).is_none());
        let (p, q): (&[usize], &[usize]) = (&[3, PARTS], &[3, PARTS, 0]);
        assert_eq!(between(&[2], q).unwrap(), [vec![2], vec![3]]);
        assert_eq!(between(q, p).unwrap(), [q.to_vec(), p.to_vec()]);
        // Under a search a row that is there for others is not of it, unless it
        // is one of the two.
        let mut o = o;
        for l in &mut o.lines {
            l.above = [&[0][..], &[0, 1], &[1]].contains(&&l.path[..]);
        }
        let between = |a: &[usize], b: &[usize]| o.between(a, b).unwrap();
        let under = [vec![0, 1, 0], vec![0, 1, 0, 0], vec![0, 2]];
        assert_eq!(
            between(&[0, 0], &[1, 0]),
            [&[vec![0, 0]], &under[..], &[vec![1, 0]]].concat()
        );
        assert_eq!(
            between(&[1], &[0, 1]),
            [&[vec![1], vec![0, 1]], &under[..]].concat()
        );
    }
}
