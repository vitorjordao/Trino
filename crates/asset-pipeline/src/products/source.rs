//! The models one platform draws, baked from their masters when a stage asks:
//! as fresh as the files, and a console's own (its override, its grading), with
//! no baked folder to go stale. One set of bakes serves every scene and tier of
//! its platform.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use trino_scene::Target;

use super::{Kept, MeshSource, key};
use crate::{Manifest, Platform};

/// A baked model's bytes and their hash; `None` for one that does not bake.
type Baked = Option<(Vec<u8>, u64)>;

/// What is baked once and shared by every [`SourceMeshes`] of a platform.
struct Bakes {
    assets: PathBuf,
    project: PathBuf,
    platform: Platform,
    manifest: Arc<Manifest>,
    /// Per model of the manifest, once asked for.
    models: BTreeMap<String, OnceLock<Baked>>,
    /// One read of each surface palette, however many models name it, and
    /// what painted masks are folded from.
    kept: Kept,
}

/// The meshes `target` draws: its platform's bakes, less the models the
/// manifest leaves out of it (`platforms = [..]`).
#[derive(Clone)]
pub struct SourceMeshes {
    bakes: Arc<Bakes>,
    target: Target,
}

impl SourceMeshes {
    pub fn new(assets: &Path, target: Target, manifest: Arc<Manifest>) -> SourceMeshes {
        let models = manifest
            .models
            .keys()
            .map(|name| (format!("models/{name}"), OnceLock::new()))
            .collect();
        let bakes = Bakes {
            assets: assets.to_path_buf(),
            project: assets.parent().unwrap_or(Path::new("")).to_path_buf(),
            platform: Platform::of(target),
            manifest,
            models,
            kept: Kept::default(),
        };
        SourceMeshes {
            bakes: Arc::new(bakes),
            target,
        }
    }

    /// The same bakes as another tier of the platform draws them.
    ///
    /// # Panics
    /// On a target of another platform: its meshes are not these.
    pub fn of(&self, target: Target) -> SourceMeshes {
        assert_eq!(
            Platform::of(target),
            self.bakes.platform,
            "another platform"
        );
        SourceMeshes {
            bakes: self.bakes.clone(),
            target,
        }
    }

    pub fn manifest(&self) -> &Manifest {
        &self.bakes.manifest
    }

    /// Whether the two share their bakes.
    pub fn shares(&self, other: &SourceMeshes) -> bool {
        Arc::ptr_eq(&self.bakes, &other.bakes)
    }

    /// How many models have been baked (or tried) so far.
    pub fn baked_count(&self) -> usize {
        let done = self.bakes.models.values().filter(|m| m.get().is_some());
        done.count()
    }

    fn baked(&self, model: &str) -> Option<&(Vec<u8>, u64)> {
        let name = model.strip_prefix("models/")?;
        let decl = self.bakes.manifest.models.get(name)?;
        if !decl.bakes_for(self.target) {
            return None;
        }
        self.bakes
            .models
            .get(model)?
            .get_or_init(|| self.bakes.bake(name, decl))
            .as_ref()
    }
}

impl Bakes {
    /// As the bake of the platform makes it; `None` when it does not bake.
    /// (Why is the model checks' to say.)
    fn bake(&self, name: &str, decl: &crate::manifest::ModelDecl) -> Baked {
        let source = crate::resolve_source(&self.assets, self.platform, &decl.file).ok()?;
        // (With the model's palette: a mesh without its surfaces would draw
        // white.)
        let mut opts = self
            .manifest
            .model_options(&self.assets, self.platform, name, decl, &self.kept.palettes)
            .ok()?;
        opts.grading = self
            .manifest
            .console_grading(&self.assets, self.platform, decl.grading.as_deref())
            .ok()?;
        let bytes = crate::bake_model(&source, &opts).ok()?;
        let mut h = key::Fnv::new();
        h.bytes(&bytes);
        Some((bytes, h.0))
    }
}

impl MeshSource for SourceMeshes {
    fn tmdl(&self, model: &str) -> Option<Cow<'_, [u8]>> {
        Some(Cow::Borrowed(&self.baked(model)?.0))
    }

    fn hash(&self, model: &str) -> Option<u64> {
        Some(self.baked(model)?.1)
    }

    fn side(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        std::fs::read(self.bakes.project.join(path))
            .ok()
            .map(Cow::Owned)
    }

    fn assets(&self) -> Option<PathBuf> {
        Some(self.bakes.assets.clone())
    }

    fn kept(&self) -> Option<&Kept> {
        Some(&self.bakes.kept)
    }
}
