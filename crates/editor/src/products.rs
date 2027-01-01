//! The scene's products (issue #381) over the viewport: made on a thread from
//! a copy of the resolved scene, drawn over it. The kept resolve is never
//! edited: picking, the Inspector and the budget read the entities.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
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

/// What the viewport draws instead of, and besides, the resolved items.
#[derive(Default)]
pub struct Overlay {
    /// The products' key: a new one is a new picture.
    pub key: u64,
    /// Items not drawn as they are (dropped, merged, replaced).
    pub hidden: BTreeSet<usize>,
    /// The generated nodes, and the items that draw another model.
    pub extra: Vec<DrawItem>,
    /// The generated meshes, to upload.
    pub models: Vec<GenModel>,
    /// What the bake would refuse.
    pub problems: Vec<String>,
    /// The box of each merged cluster, for the view to outline.
    pub clusters: Vec<trino_core::Aabb>,
}

impl Overlay {
    /// The overlay of `made` over the items it was made from.
    fn new(resolved: &Resolved, made: Products) -> Overlay {
        let mut hidden = BTreeSet::new();
        // (An item with two edits is drawn once, with both.)
        let mut changed: BTreeMap<usize, DrawItem> = BTreeMap::new();
        for (index, edit) in &made.edits {
            let i = *index as usize;
            let Some(original) = resolved.items.get(i) else {
                continue;
            };
            match edit {
                Edit::Drop | Edit::NoModel => {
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
                // (The masks are the painting lane's to draw.)
                Edit::Mask { .. } => {}
            }
        }
        let mut extra: Vec<DrawItem> = changed.into_values().collect();
        let mut nodes = Resolved::default();
        products::apply(
            &mut nodes,
            &Products {
                edits: Vec::new(),
                ..made.clone()
            },
        );
        extra.append(&mut nodes.items);
        let clusters = made
            .nodes
            .iter()
            .filter_map(|node| cluster_box(node, &made.models));
        let clusters = clusters.collect();
        Overlay {
            key: made.key,
            hidden,
            extra,
            models: made.models,
            problems: made.problems.into_iter().map(|p| p.message).collect(),
            clusters,
        }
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

/// What the job reads, handed to its thread.
pub struct Work {
    pub resolved: Resolved,
    pub lib: Arc<Library>,
    /// The PC's baked models by logical path, shared with the project.
    pub models: Vec<(String, Arc<Vec<u8>>)>,
    pub root: PathBuf,
    /// The open scene's file, relative to the project.
    pub file: String,
    pub target: Target,
}

impl Work {
    /// `None` when `cancel` stopped it.
    fn make(self, cancel: &AtomicBool) -> Option<Overlay> {
        let assets = self.root.join("assets");
        let manifest = match Manifest::load(&assets.join("manifest.toml")) {
            Ok(manifest) => manifest,
            Err(e) => {
                return Some(Overlay {
                    problems: vec![e.to_string()],
                    ..Overlay::default()
                });
            }
        };
        let models: BTreeMap<String, Arc<Vec<u8>>> = self.models.into_iter().collect();
        let baked = MapMeshes {
            models: &models,
            project: &self.root,
        };
        // (Another target's meshes are its own: its overrides, its grading.)
        let own;
        let meshes: &dyn MeshSource = match self.target {
            Target::Pc => &baked,
            target => {
                own = SourceMeshes::new(&assets, Platform::of(target), &manifest);
                &own
            }
        };
        let req = Request {
            scene: products::scene_name(&manifest, &self.file),
            target: self.target,
            lib: &self.lib,
            manifest: &manifest,
            meshes,
            stages: Stages::ALL,
            cancel: Some(cancel),
        };
        let made = products::generate_or_stop(&self.resolved, &req)?;
        Some(Overlay::new(&self.resolved, made))
    }
}

/// A view's products: made on a thread, the originals drawn until they come.
#[derive(Default)]
pub struct Shown {
    job: Later<(Target, Option<Overlay>)>,
    /// What runs is of, and what stops it.
    running: Option<((Content, Target), Arc<AtomicBool>)>,
    /// The content and target the overlay is of: its item indices say
    /// nothing of any other.
    have: Option<(Content, Target)>,
    overlay: Option<Overlay>,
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

    /// Follow the scene `resolved`, of `content`. `work` takes what the job
    /// needs, asked only when one starts. Gives the problems to say, when
    /// they are new ones.
    pub fn frame(
        &mut self,
        ctx: &egui::Context,
        doc: u64,
        content: Content,
        resolved: &Resolved,
        target: Target,
        work: impl FnOnce() -> Work,
    ) -> Vec<String> {
        if self.job.turn_to(doc) {
            self.cancel(None);
            self.running = None;
            self.have = None;
            self.overlay = None;
            self.said.clear();
        }
        let now = (content, target);
        if self.have == Some(now) {
            return Vec::new();
        }
        self.have = None;
        self.overlay = None;
        self.cancel(Some(now));
        if !products::wanted(resolved) {
            self.have = Some(now);
            self.said.clear();
            return Vec::new();
        }
        let mut started = None;
        let got = self.job.frame(ctx, content, None, || {
            let work = work();
            let stop = Arc::new(AtomicBool::new(false));
            started = Some(stop.clone());
            move || (target, work.make(&stop))
        });
        if let Some(stop) = started {
            self.running = Some((now, stop));
        }
        let Some((of, (made_for, made))) = got else {
            return Vec::new();
        };
        self.running = None;
        let Some(overlay) = made.filter(|_| (of, made_for) == now) else {
            // Of what was before: the next frame starts one of what is.
            ctx.request_repaint();
            return Vec::new();
        };
        let new = overlay.problems != self.said;
        self.said.clone_from(&overlay.problems);
        self.have = Some(now);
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
            let work = || Work {
                resolved: self.resolved.clone(),
                lib: Arc::new(Library::default()),
                models: Vec::new(),
                root: self.dir.path().to_path_buf(),
                file: "scenes/s.scene.ron".into(),
                target,
            };
            let content = (rev, 0, 0);
            self.shown
                .frame(&self.ctx, 1, content, &self.resolved, target, work);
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
        view.frame(2, Target::Pc);
        assert!(view.shown.overlay().is_none());
        view.until_shown(2, Target::Pc);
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
