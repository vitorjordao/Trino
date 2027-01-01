//! The scene's products (issue #381) over the viewport: made on a thread from
//! a copy of the resolved scene, drawn over it. The kept resolve is never
//! edited: picking, the Inspector and the budget read the entities.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use eframe::egui;
use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::products::{self, Edit, GenModel, MapMeshes, Products, Request, Stages};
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
}

impl Overlay {
    /// The overlay of `made` over the items it was made from.
    fn new(resolved: &Resolved, made: Products) -> Overlay {
        let mut hidden = BTreeSet::new();
        let mut extra = Vec::new();
        for (index, edit) in &made.edits {
            let i = *index as usize;
            let Some(item) = resolved.items.get(i) else {
                continue;
            };
            match edit {
                Edit::Drop | Edit::NoModel => {
                    hidden.insert(i);
                }
                Edit::Model { model, lod } => {
                    let Some(m) = made.models.get(*model) else {
                        continue;
                    };
                    let mut item = item.clone();
                    item.model = Some((m.id, m.name.clone()));
                    item.lod.clone_from(lod);
                    hidden.insert(i);
                    extra.push(item);
                }
                // (The masks are the painting lane's to draw.)
                Edit::Mask { .. } => {}
            }
        }
        let mut nodes = Resolved::default();
        products::apply(
            &mut nodes,
            &Products {
                edits: Vec::new(),
                ..made.clone()
            },
        );
        extra.append(&mut nodes.items);
        Overlay {
            key: made.key,
            hidden,
            extra,
            models: made.models,
        }
    }
}

/// What the job reads, copied for its thread.
pub struct Work {
    pub resolved: Resolved,
    pub lib: Library,
    /// Every baked model by logical path.
    pub models: BTreeMap<String, Vec<u8>>,
    pub root: PathBuf,
    /// The open scene's file, relative to the project.
    pub file: String,
    pub target: Target,
}

impl Work {
    fn make(self) -> Option<Overlay> {
        let manifest = Manifest::load(&self.root.join("assets/manifest.toml")).ok()?;
        let meshes = MapMeshes {
            models: &self.models,
            project: &self.root,
        };
        let req = Request {
            scene: products::scene_name(&manifest, &self.file),
            target: self.target,
            lib: &self.lib,
            manifest: &manifest,
            meshes: &meshes,
            stages: Stages::ALL,
            cancel: None,
        };
        let made = products::generate(&self.resolved, &req);
        Some(Overlay::new(&self.resolved, made))
    }
}

/// A view's products: the ones shown, and those on their way.
#[derive(Default)]
pub struct Shown {
    job: Later<Option<Overlay>>,
    /// The content and target the overlay is of.
    have: Option<(Content, Target)>,
    overlay: Option<Overlay>,
    /// The content whose scene wants none (asked once).
    none: Option<(Content, Target)>,
}

impl Shown {
    /// The overlay to draw, if any.
    pub fn overlay(&self) -> Option<&Overlay> {
        self.overlay.as_ref()
    }

    /// Follow the scene `resolved`, of `content`. `work` copies what the job
    /// needs, asked only when one starts.
    pub fn frame(
        &mut self,
        ctx: &egui::Context,
        doc: u64,
        content: Content,
        resolved: &Resolved,
        target: Target,
        work: impl FnOnce() -> Work,
    ) {
        if self.job.turn_to(doc) {
            self.have = None;
            self.overlay = None;
            self.none = None;
        }
        if self.none == Some((content, target)) || self.have == Some((content, target)) {
            return;
        }
        if !products::wanted(resolved) {
            self.overlay = None;
            self.none = Some((content, target));
            return;
        }
        if resolved.items.len() <= crate::later::IN_FRAME {
            self.overlay = work().make();
            self.have = Some((content, target));
            return;
        }
        let have = self.have.filter(|h| h.1 == target).map(|h| h.0);
        let made = self.job.frame(ctx, content, have, || {
            let work = work();
            move || work.make()
        });
        if let Some((of, made)) = made {
            self.have = Some((of, target));
            self.overlay = made;
        }
    }
}
