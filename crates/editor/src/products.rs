//! The scene's products (issue #381) over the viewport: made on a thread from
//! a copy of the resolved scene, drawn over it. The kept resolve is never
//! edited: picking, the Inspector and the budget read the entities.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use trino_asset_pipeline::products::{
    self, Edit, GenModel, GenNode, Kind, MapMeshes, MeshSource, Products, Request, SourceMeshes,
    Stages,
};
use trino_asset_pipeline::{Manifest, Platform};
use trino_scene::{DrawItem, Library, Resolved, Target};

use crate::kept::Content;
use crate::later::Later;
use crate::scenes::Watched;

/// The folders the scene's products read (issue #381) that nothing else
/// watches.
pub const FOLDERS: [&str; 3] = ["paint", "kits", "assets/foliage"];

/// Watch those that are there, at start and whenever one comes or goes (the
/// first stroke of a project makes `paint/`). True when one did.
pub fn follow_folders(
    root: &Path,
    watched: &mut Watched,
    watch: &mut dyn FnMut(&Path) -> bool,
) -> bool {
    let mut changed = false;
    for dir in FOLDERS {
        let path = Path::new(dir);
        let there = root.join(path).is_dir();
        let known = watched.trees.iter().any(|t| t == path);
        if there && !known {
            // (One that cannot be watched is not asked again.)
            watch(path);
            watched.trees.push(path.to_path_buf());
            changed = true;
        } else if !there && known {
            watched.trees.retain(|t| t != path);
            changed = true;
        }
    }
    changed
}

/// The console meshes baked for the jobs, by platform, kept while the assets
/// are the same.
#[derive(Default)]
pub struct Sources {
    of: Option<(u64, u64)>,
    by_platform: BTreeMap<&'static str, SourceMeshes>,
}

impl Sources {
    /// The meshes `target` draws, of the assets as `of` counts them. `None`
    /// for the PC, whose meshes are the project's loaded ones, and for a
    /// manifest that does not load (the job says why).
    pub fn get(&mut self, of: (u64, u64), root: &Path, target: Target) -> Option<SourceMeshes> {
        if self.of != Some(of) {
            self.of = Some(of);
            self.by_platform.clear();
        }
        if target == Target::Pc {
            return None;
        }
        let key = Platform::of(target).key();
        if let Some(meshes) = self.by_platform.get(key) {
            return Some(meshes.of(target));
        }
        let assets = root.join("assets");
        let manifest = Manifest::load(&assets.join("manifest.toml")).ok()?;
        let meshes = SourceMeshes::new(&assets, target, Arc::new(manifest));
        self.by_platform.insert(key, meshes.clone());
        Some(meshes)
    }
}

/// What the viewport draws instead of, and besides, the resolved items.
#[derive(Default)]
pub struct Overlay {
    /// The products' key: a new one is a new picture.
    pub key: u64,
    /// Items not drawn as they are (dropped, merged, replaced).
    pub hidden: BTreeSet<usize>,
    /// The generated nodes, and the items that draw another model.
    pub extra: Vec<DrawItem>,
    /// The item each of the first [`Overlay::extra`] is a copy of, ascending:
    /// one that draws another model (a burned decal's) or leaves for a proxy.
    pub copies: Vec<usize>,
    /// The items of [`Overlay::hidden`] that a cluster draws for (and any
    /// other the products took a model from), not those a copy stands for.
    pub merged: BTreeSet<usize>,
    /// The generated meshes, to upload.
    pub models: Vec<GenModel>,
    /// The `TFOL` blobs of the scene's plants by name, which no item draws.
    pub foliage: Vec<(String, Arc<Vec<u8>>)>,
    /// The painted mask an item draws over its model, by item (issue #372).
    pub masks: BTreeMap<usize, u32>,
    /// The mask of each of [`Overlay::extra`].
    pub extra_masks: Vec<Option<u32>>,
    /// The masks' blobs, to upload.
    pub mask_blobs: Vec<(u32, Vec<u8>)>,
    /// What the bake would refuse.
    pub problems: Vec<String>,
    /// The box of each merged cluster, for the view to outline.
    pub clusters: Vec<trino_core::Aabb>,
}

impl Overlay {
    /// The overlay of `made` over the items it was made from.
    fn new(resolved: &Resolved, made: Products) -> Overlay {
        let mut hidden = BTreeSet::new();
        let mut merged = BTreeSet::new();
        // (An item with two edits is drawn once, with both.)
        let mut changed: BTreeMap<usize, DrawItem> = BTreeMap::new();
        let mut masks = BTreeMap::new();
        for (index, edit) in &made.edits {
            let i = *index as usize;
            let Some(original) = resolved.items.get(i) else {
                continue;
            };
            match edit {
                Edit::Drop | Edit::NoModel => {
                    if original.model.is_some() {
                        merged.insert(i);
                    }
                    hidden.insert(i);
                    changed.remove(&i);
                }
                Edit::Model { model, lod } => {
                    let Some(m) = made.models.get(*model) else {
                        continue;
                    };
                    let item = changed.entry(i).or_insert_with(|| original.clone());
                    item.model = Some((m.id, m.name.clone()));
                    item.lod.clone_from(lod);
                    hidden.insert(i);
                }
                Edit::Cull { distance, reach } => {
                    let item = changed.entry(i).or_insert_with(|| original.clone());
                    products::cull_at(&mut item.lod, *distance, *reach);
                    hidden.insert(i);
                }
                Edit::Mask { blob } => {
                    if let Some(b) = made.blobs.get(*blob) {
                        masks.insert(i, b.id);
                    }
                }
            }
        }
        let (copies, mut extra): (Vec<usize>, Vec<DrawItem>) = changed.into_iter().unzip();
        let mut nodes = Resolved::default();
        let node_masks = products::apply_with_masks(
            &mut nodes,
            &Products {
                edits: Vec::new(),
                ..made.clone()
            },
        );
        // A copy that is only culled keeps its item's mask; a replaced one has
        // its colors in its vertices (and no mask edit).
        let mut extra_masks: Vec<Option<u32>> =
            copies.iter().map(|i| masks.get(i).copied()).collect();
        extra_masks.extend(node_masks);
        extra.append(&mut nodes.items);
        let clusters = made
            .nodes
            .iter()
            .filter_map(|node| cluster_box(node, &made.models));
        let clusters = clusters.collect();
        let mask_blobs = (made.blobs.iter())
            .filter(|b| b.format == "TPNM")
            .map(|b| (b.id, b.bytes.clone()))
            .collect();
        Overlay {
            key: made.key,
            hidden,
            extra,
            copies,
            merged,
            models: made.models,
            masks,
            extra_masks,
            mask_blobs,
            foliage: made
                .blobs
                .into_iter()
                .filter(|b| b.format == "TFOL")
                .map(|b| (b.name, Arc::new(b.bytes)))
                .collect(),
            problems: made
                .problems
                .into_iter()
                .chain(made.warnings)
                .map(|p| p.message)
                .collect(),
            clusters,
        }
    }
}

impl Overlay {
    /// Whether `item` is a merged cluster's node.
    pub fn is_cluster(&self, item: &DrawItem) -> bool {
        let id = item.model.as_ref().map(|m| m.0);
        (self.models.iter()).any(|m| m.kind == Kind::Cluster && Some(m.id) == id)
    }
}

/// The world box of a cluster's node (its matrix is a translation).
fn cluster_box(node: &GenNode, models: &[GenModel]) -> Option<trino_core::Aabb> {
    let model = models.get(node.model?)?;
    if model.kind != Kind::Cluster {
        return None;
    }
    let (lo, hi) = trino_core::Mesh::from_tmdl(&model.tmdl).ok()?.aabb()?;
    Some(trino_core::Aabb {
        min: node.matrix.transform_point(lo),
        max: node.matrix.transform_point(hi),
    })
}

/// What the job reads besides the resolved scene, handed to its thread.
pub struct Work {
    pub lib: Arc<Library>,
    /// The PC's baked models by logical path, shared with the project.
    pub models: Vec<(String, Arc<Vec<u8>>)>,
    /// A console's ([`Sources`]).
    pub meshes: Option<SourceMeshes>,
    pub root: PathBuf,
    /// The open scene's file, relative to the project.
    pub file: String,
    pub target: Target,
}

impl Work {
    /// `None` when `cancel` stopped it.
    fn make(self, resolved: &Resolved, cancel: &AtomicBool) -> Option<Overlay> {
        match self.products(resolved, Some(cancel)) {
            Ok(made) => Some(Overlay::new(resolved, made?)),
            Err(e) => Some(Overlay {
                problems: vec![e],
                ..Overlay::default()
            }),
        }
    }

    /// The products themselves, as Play here applies them; `None` when
    /// `cancel` stopped it, an error for a manifest that does not load.
    pub fn products(
        self,
        resolved: &Resolved,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Products>, String> {
        let loaded;
        let models: BTreeMap<String, Arc<Vec<u8>>> = self.models.into_iter().collect();
        let baked = MapMeshes {
            models: &models,
            project: &self.root,
        };
        // (Another target's meshes are its own: its overrides, its grading.)
        let (manifest, meshes): (&Manifest, &dyn MeshSource) = match &self.meshes {
            Some(own) => (own.manifest(), own),
            None => {
                loaded = Manifest::load(&self.root.join("assets/manifest.toml"));
                match &loaded {
                    Ok(manifest) => (manifest, &baked),
                    Err(e) => return Err(e.to_string()),
                }
            }
        };
        let req = Request {
            scene: products::scene_name(manifest, &self.file),
            target: self.target,
            lib: &self.lib,
            manifest,
            meshes,
            stages: Stages::ALL,
            cancel,
        };
        Ok(products::generate_or_stop(resolved, &req))
    }
}

/// `held` made what `now` is, by copying the items that differ: a copy of
/// 10,000 items is 4.5 ms of the UI thread, and a drag changes a few.
fn follow(held: Option<Resolved>, now: &Resolved) -> Resolved {
    match held {
        Some(held) if held.items.len() == now.items.len() => {
            let mut to = now.but_items();
            to.items = held.items;
            for (to, from) in to.items.iter_mut().zip(&now.items) {
                if to != from {
                    to.clone_from(from);
                }
            }
            to
        }
        _ => now.clone(),
    }
}

/// The items' count, owners and names: equal while an index names the item
/// it did.
fn items_of(resolved: &Resolved) -> u64 {
    let mut h = DefaultHasher::new();
    resolved.items.len().hash(&mut h);
    for item in &resolved.items {
        (&item.owner, &item.name).hash(&mut h);
    }
    h.finish()
}

/// A view's products: made on a thread, the originals drawn until they come.
#[derive(Default)]
pub struct Shown {
    job: Later<(Target, u64, Option<Overlay>, Resolved)>,
    /// The scene as the last job read it, back from its thread ([`follow`]).
    held: Option<Resolved>,
    /// What runs is of, and what stops it.
    running: Option<((Content, Target), Arc<AtomicBool>)>,
    /// The content and target the products are up to date with.
    have: Option<(Content, Target)>,
    overlay: Option<Overlay>,
    /// What the overlay's item indices stand on ([`items_of`]), and its
    /// target.
    over: Option<(u64, Target)>,
    /// [`items_of`] the content last seen.
    seen: Option<(Content, u64)>,
    /// The problems last said.
    said: Vec<String>,
}

impl Shown {
    /// The overlay to draw, if any.
    pub fn overlay(&self) -> Option<&Overlay> {
        self.overlay.as_ref()
    }

    fn cancel(&self, unless: Option<(Content, Target)>) {
        if let Some((of, stop)) = &self.running
            && Some(*of) != unless
        {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// Follow the scene `resolved`, of `content`; `rev` counts the changes
    /// of the files beside it (a painted mask, a kit). `work` takes what the
    /// job needs, asked only when one starts. Gives the problems to say,
    /// when they are new ones.
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &mut self,
        ctx: &egui::Context,
        doc: u64,
        content: Content,
        rev: u64,
        resolved: &Resolved,
        target: Target,
        work: impl FnOnce() -> Work,
    ) -> Vec<String> {
        if self.job.turn_to(doc) {
            self.cancel(None);
            self.running = None;
            self.have = None;
            self.overlay = None;
            self.over = None;
            self.seen = None;
            self.held = None;
            self.said.clear();
        }
        // (Both counts only grow.)
        let content = (content.0, content.1, content.2.wrapping_add(rev));
        let now = (content, target);
        if self.have == Some(now) {
            return Vec::new();
        }
        self.have = None;
        if !products::wanted(resolved) {
            self.cancel(Some(now));
            self.overlay = None;
            self.over = None;
            self.held = None;
            self.have = Some(now);
            self.said.clear();
            return Vec::new();
        }
        // The old overlay is drawn until the new one comes, while its item
        // indices still name the same items: a decal stays while it moves.
        let items = match self.seen {
            Some((of, items)) if of == content => items,
            _ => items_of(resolved),
        };
        self.seen = Some((content, items));
        // While it does, a running job is left to finish and another starts
        // at once: what is drawn follows a drag, a job behind.
        let live = self.over == Some((items, target));
        if !live {
            self.cancel(Some(now));
            self.overlay = None;
            self.over = None;
        }
        let mut started = None;
        let mut held = self.held.take();
        let got = self.job.start(ctx, content, None, live, || {
            let work = work();
            let scene = follow(held.take(), resolved);
            let stop = Arc::new(AtomicBool::new(false));
            started = Some(stop.clone());
            move || {
                let made = work.make(&scene, &stop);
                (target, rev, made, scene)
            }
        });
        self.held = held;
        if let Some(stop) = started {
            self.running = Some((now, stop));
        }
        let Some((of, (made_for, read, made, scene))) = got else {
            return Vec::new();
        };
        self.held = Some(scene);
        self.running = None;
        let current = (of, made_for) == now;
        // (A job begun before a stroke would put the old paint back.)
        let old = read != rev;
        let Some(overlay) = made.filter(|_| !old && (current || (live && made_for == target)))
        else {
            // Of what was before: the next frame starts one of what is.
            ctx.request_repaint();
            return Vec::new();
        };
        if !current {
            // Where the drag was: shown, and made again.
            self.overlay = Some(overlay);
            ctx.request_repaint();
            return Vec::new();
        }
        let new = overlay.problems != self.said;
        self.said.clone_from(&overlay.problems);
        self.have = Some(now);
        self.over = Some((items, target));
        self.overlay = Some(overlay);
        match new {
            true => self.said.clone(),
            false => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{Scene, resolve_for};

    /// A project with an empty manifest, and a scene of `others` entities
    /// beside one with a decal (which is what asks for products).
    fn project(others: usize) -> (tempfile::TempDir, Resolved) {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(assets.join("manifest.toml"), "version = 1\n").unwrap();
        let mut entities = String::from(
            r#"(name: "mark", decal: Some((material: "materials/x", size: (1.0, 1.0, 1.0)))),"#,
        );
        for i in 0..others {
            entities.push_str(&format!(r#"(name: "e{i}"),"#));
        }
        let text = format!(r#"(version: 18, name: "s", entities: [{entities}])"#);
        let scene = Scene::from_ron(&text).unwrap();
        let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        (dir, resolved)
    }

    struct View {
        ctx: egui::Context,
        shown: Shown,
        dir: tempfile::TempDir,
        resolved: Resolved,
    }

    impl View {
        fn new(others: usize) -> View {
            let (dir, resolved) = project(others);
            View {
                ctx: egui::Context::default(),
                shown: Shown::default(),
                dir,
                resolved,
            }
        }

        fn frame(&mut self, rev: u64, target: Target) {
            self.frame_with(rev, 0, target);
        }

        fn frame_with(&mut self, rev: u64, files: u64, target: Target) {
            let work = || Work {
                lib: Arc::new(Library::default()),
                models: Vec::new(),
                meshes: None,
                root: self.dir.path().to_path_buf(),
                file: "scenes/s.scene.ron".into(),
                target,
            };
            let content = (rev, 0, 0);
            self.shown
                .frame(&self.ctx, 1, content, files, &self.resolved, target, work);
        }

        fn until_shown(&mut self, rev: u64, target: Target) {
            for _ in 0..2_000 {
                self.frame(rev, target);
                if self.shown.overlay().is_some() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("the products never came");
        }
    }

    /// What the UI thread does for the products while a projector is dragged
    /// in a scene of 10,000 entities, each part timed (ADR 0129):
    /// `cargo test --release -p trino-editor --bin trino-editor
    /// the_ui_threads_share -- --ignored --nocapture`.
    #[test]
    #[ignore = "a timing, printed"]
    fn the_ui_threads_share_of_a_drag() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let lib = Library::load(&root);
        let mut entities = String::from(
            r#"(name: "mark", static: true, decal: Some((material: "materials/grime", size: (1.0, 1.0, 1.0)))),"#,
        );
        for i in 0..10_000 {
            let (x, z) = (i % 100, i / 100);
            entities.push_str(&format!(
                r#"(name: "e{i}", static: true, transform: (pos: ({x}.0, 0.0, {z}.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/crate"))),"#
            ));
        }
        let text = format!(r#"(version: 18, name: "s", entities: [{entities}])"#);
        let scene = Scene::from_ron(&text).unwrap();
        let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
        let time = |what: &str, f: &mut dyn FnMut()| {
            let mut took: Vec<_> = (0..9)
                .map(|_| {
                    let start = std::time::Instant::now();
                    f();
                    start.elapsed()
                })
                .collect();
            took.sort();
            println!(
                "drag of {} items: {what} {:?}",
                resolved.items.len(),
                took[4]
            );
        };
        time("wanted", &mut || {
            std::hint::black_box(products::wanted(&resolved));
        });
        time("items_of", &mut || {
            std::hint::black_box(items_of(&resolved));
        });
        let mut held = Some(resolved.clone());
        let mut moved = resolved.clone();
        moved.items[0].matrix.m[0][3] += 1.0;
        let mut flip = false;
        time("the job's copy brought up to date, one moved", &mut || {
            flip = !flip;
            let now = if flip { &moved } else { &resolved };
            held = Some(follow(held.take(), now));
        });
        assert!(held == Some(if flip { moved } else { resolved.clone() }));
        time("copy of the resolved scene", &mut || {
            std::hint::black_box(resolved.clone());
        });
        // (The editor's own resolve of the dragged scene, for scale.)
        time("resolve", &mut || {
            std::hint::black_box(resolve_for(&scene, &lib, 0.0, Target::Pc));
        });
    }

    #[test]
    fn the_jobs_copy_follows_the_scene() {
        let (_dir, mut now) = project(3);
        let mut held = follow(None, &now);
        assert!(held == now);
        now.items[2].matrix.m[0][3] += 1.0;
        now.items[3].name = "renamed".into();
        now.linear_light = true;
        held = follow(Some(held), &now);
        assert!(held == now, "a moved item, a renamed one, a setting");
        now.items.pop();
        held = follow(Some(held), &now);
        assert!(held == now, "one fewer");
    }

    #[test]
    fn a_small_scene_is_not_made_on_the_ui_thread() {
        let mut view = View::new(0);
        view.frame(1, Target::Pc);
        assert!(view.shown.overlay().is_none());
        view.until_shown(1, Target::Pc);
    }

    #[test]
    fn the_products_of_the_scene_before_are_not_drawn() {
        // (Its item indices would hide the wrong neighbours.)
        let mut view = View::new(crate::later::IN_FRAME + 1);
        view.until_shown(1, Target::Pc);
        view.resolved.items.remove(1);
        view.frame(2, Target::Pc);
        assert!(view.shown.overlay().is_none());
        view.until_shown(2, Target::Pc);
    }

    #[test]
    fn an_edit_that_moves_no_index_keeps_the_overlay() {
        // (A decal has nothing else to draw while its job runs.)
        let mut view = View::new(crate::later::IN_FRAME + 1);
        view.until_shown(1, Target::Pc);
        view.resolved.items[0].matrix.m[0][3] += 1.0;
        view.frame(2, Target::Pc);
        assert!(view.shown.overlay().is_some(), "it blinked");
        view.resolved.items[1].name = "renamed".into();
        view.frame(3, Target::Pc);
        assert!(view.shown.overlay().is_none());
    }

    #[test]
    fn a_drag_is_followed_while_it_still_moves() {
        let mut view = View::new(crate::later::IN_FRAME + 1);
        view.until_shown(1, Target::Pc);
        // A content of its own every frame: nothing ever settles, and jobs
        // still come through.
        let mut came = 0;
        for rev in 2..2_000 {
            view.resolved.items[0].matrix.m[0][3] += 0.001;
            view.frame(rev, Target::Pc);
            came += (view.shown.running.is_none() && view.shown.overlay().is_some()) as u32;
            if came > 2 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("no job of the drag ever came");
    }

    #[test]
    fn a_new_side_file_makes_the_products_again() {
        let mut view = View::new(0);
        view.until_shown(1, Target::Pc);
        view.frame_with(1, 1, Target::Pc);
        assert_ne!(view.shown.have, Some(((1, 0, 1), Target::Pc)));
        for _ in 0..2_000 {
            view.frame_with(1, 1, Target::Pc);
            if view.shown.have == Some(((1, 0, 1), Target::Pc)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("never made again");
    }

    #[test]
    fn what_a_job_read_before_a_file_was_written_is_not_shown() {
        // (Issue #372: it would put the old paint back on screen.)
        let mut view = View::new(crate::later::IN_FRAME + 1);
        view.until_shown(1, Target::Pc);
        let before = view.shown.overlay().expect("shown").key;
        // A drag starts a job at once, which ends before the next frame.
        view.resolved.items[0].matrix.m[0][3] += 1.0;
        view.frame(2, Target::Pc);
        assert!(view.shown.running.is_some());
        std::thread::sleep(std::time::Duration::from_millis(500));
        // A file is written before that frame takes the job's result.
        view.frame_with(2, 1, Target::Pc);
        assert_eq!(view.shown.overlay().expect("still shown").key, before);
        for _ in 0..2_000 {
            view.frame_with(2, 1, Target::Pc);
            if view.shown.overlay().is_some_and(|o| o.key != before) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("never made again");
    }

    #[test]
    fn the_console_meshes_are_baked_once_while_the_assets_stay() {
        let (dir, _) = project(0);
        let mut sources = Sources::default();
        let mut get = |of, target| sources.get(of, dir.path(), target);
        assert!(get((1, 0), Target::Pc).is_none());
        let n64 = get((1, 0), Target::N64).unwrap();
        assert!(n64.shares(&get((1, 0), Target::N64).unwrap()));
        assert!(n64.shares(&get((1, 0), Target::N64Expanded).unwrap()));
        assert!(!n64.shares(&get((1, 0), Target::N3ds).unwrap()));
        assert!(!n64.shares(&get((1, 1), Target::N64).unwrap()));
    }

    #[test]
    fn a_folder_made_later_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let mut watched = Watched::default();
        let mut asked: Vec<PathBuf> = Vec::new();
        let mut follow = |watched: &mut Watched| {
            follow_folders(dir.path(), watched, &mut |d| {
                asked.push(d.to_path_buf());
                true
            })
        };
        assert!(!follow(&mut watched));
        std::fs::create_dir_all(dir.path().join("paint")).unwrap();
        std::fs::create_dir_all(dir.path().join("assets/foliage")).unwrap();
        assert!(follow(&mut watched));
        assert!(!follow(&mut watched), "once");
        std::fs::remove_dir(dir.path().join("paint")).unwrap();
        assert!(follow(&mut watched));
        std::fs::create_dir_all(dir.path().join("paint")).unwrap();
        assert!(follow(&mut watched), "and again");
        let folders = ["paint", "assets/foliage", "paint"];
        assert_eq!(asked, folders.map(PathBuf::from));
    }

    #[test]
    fn a_job_of_another_target_is_dropped() {
        let mut view = View::new(crate::later::IN_FRAME + 1);
        view.frame(1, Target::N64);
        view.frame(1, Target::N64);
        assert!(view.shown.running.is_some());
        std::thread::sleep(std::time::Duration::from_millis(500));
        view.frame(1, Target::N3ds);
        assert!(
            view.shown.overlay().is_none(),
            "the N64's, shown as the 3DS's"
        );
        view.until_shown(1, Target::N3ds);
        assert_eq!(view.shown.have, Some(((1, 0, 0), Target::N3ds)));
    }
}
