//! The models one platform draws, baked from their masters when a stage asks:
//! as fresh as the files, and a console's own (its override, its grading), with
//! no baked folder to go stale.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{MeshSource, key};
use crate::{Manifest, Platform};

/// A baked model's bytes and their hash; `None` for one that does not bake.
type Baked = Option<(Vec<u8>, u64)>;
/// Per model of a manifest, what was baked of it.
pub(crate) type Bakes = BTreeMap<String, OnceLock<Baked>>;

pub struct SourceMeshes<'a> {
    assets: PathBuf,
    project: PathBuf,
    platform: Platform,
    manifest: &'a Manifest,
    /// Per model of the manifest: its bytes and their hash, once asked for.
    models: BTreeMap<String, OnceLock<Baked>>,
}

impl<'a> SourceMeshes<'a> {
    pub fn new(assets: &Path, platform: Platform, manifest: &'a Manifest) -> SourceMeshes<'a> {
        let models = manifest
            .models
            .keys()
            .map(|name| (format!("models/{name}"), OnceLock::new()))
            .collect();
        SourceMeshes {
            assets: assets.to_path_buf(),
            project: assets.parent().unwrap_or(Path::new("")).to_path_buf(),
            platform,
            manifest,
            models,
        }
    }

    /// With what another one of this manifest and platform baked before.
    pub(crate) fn with(mut self, bakes: Bakes) -> SourceMeshes<'a> {
        self.models.extend(bakes);
        self
    }

    pub(crate) fn into_bakes(self) -> Bakes {
        self.models
    }

    /// As the bake of the platform makes it; `None` when it does not bake.
    /// (Why is the model checks' to say.)
    fn bake(&self, logical: &str) -> Baked {
        let name = logical.strip_prefix("models/")?;
        let decl = self.manifest.models.get(name)?;
        let source = crate::resolve_source(&self.assets, self.platform, &decl.file).ok()?;
        let mut opts = decl.options_for(self.platform, name);
        opts.grading = self
            .manifest
            .console_grading(&self.assets, self.platform, decl.grading.as_deref())
            .ok()?;
        let bytes = crate::bake_model(&source, &opts).ok()?;
        let mut h = key::Fnv::new();
        h.bytes(&bytes);
        Some((bytes, h.0))
    }

    fn baked(&self, model: &str) -> Option<&(Vec<u8>, u64)> {
        self.models
            .get(model)?
            .get_or_init(|| self.bake(model))
            .as_ref()
    }
}

impl MeshSource for SourceMeshes<'_> {
    fn tmdl(&self, model: &str) -> Option<Cow<'_, [u8]>> {
        Some(Cow::Borrowed(&self.baked(model)?.0))
    }

    fn hash(&self, model: &str) -> Option<u64> {
        Some(self.baked(model)?.1)
    }

    fn side(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        std::fs::read(self.project.join(path)).ok().map(Cow::Owned)
    }
}
