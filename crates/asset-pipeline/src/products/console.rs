//! A scene of a console bake (`cargo xtask build n64|3ds`): its TSCN per
//! hardware tier, and the files its products add to the image.

use std::collections::BTreeMap;
use std::path::Path;

use trino_core::{HwTier, ModelId, asset_id};
use trino_scene::{DrawItem, LodDraw, LodItem, Resolved};

use super::{
    MapMeshes, Products, Request, Stages, generate, resolve_scene, scene_name, write_tscn,
};
use crate::console_models::ConsoleModels;
use crate::{Manifest, Platform, TierBlob, manifest::BlobDecl};

/// A file a product adds to a console image.
pub struct ConsoleFile {
    /// [`super::gen_name`].
    pub logical: String,
    pub id: u32,
    /// The index.tsv kind: `model` (a TMDL) or `blob`.
    pub kind: &'static str,
    /// `None`: both tiers load it.
    pub tier: Option<HwTier>,
    pub bytes: Vec<u8>,
    /// Empty = boot.
    pub groups: Vec<String>,
}

pub struct ConsoleScene {
    pub tscn: Vec<TierBlob>,
    /// In name order, a `base` before its `expanded` twin.
    pub files: Vec<ConsoleFile>,
}

/// Bake the scene `decl` for a console, graded when it asks, with the
/// products made from the image's `models`.
pub fn console_scene(
    assets_root: &Path,
    manifest: &Manifest,
    decl: &BlobDecl,
    platform: Platform,
    models: &ConsoleModels,
) -> Result<ConsoleScene, String> {
    let project = assets_root.parent().unwrap_or(Path::new(""));
    let lut = crate::model::scene_grading(assets_root, manifest, decl, platform)?;
    let lut = lut.as_deref().map(trino_core::Lut::parse).transpose();
    let lut = lut.map_err(|e| format!("{}: {e:?}", decl.file))?;
    // (Made once for the image: they cost a bake of every model.)
    let facts = models.facts.clone();
    let lib = crate::model::scene_library(assets_root, &decl.file, facts)?;
    let meshes = MapMeshes {
        models: &models.blobs,
        project,
    };
    let scene = scene_name(manifest, &decl.file);
    // Base first, then the expanded tier (`tier_twins`' order).
    let mut made: Vec<Products> = Vec::new();
    let tscn = crate::tier_twins(platform, |target| {
        let req = Request {
            scene,
            target,
            lib: &lib,
            manifest,
            meshes: &meshes,
            stages: Stages::ALL,
            cancel: None,
        };
        let (authored, mut resolved) =
            resolve_scene(project, &decl.file, &lib, target, lut.as_ref())?;
        absent_level(&decl.file, &resolved, models)?;
        let products = generate(&resolved, &req);
        let blob = write_tscn(&decl.file, &authored, &mut resolved, &products)?;
        made.push(products);
        Ok(blob)
    })?;
    Ok(ConsoleScene {
        tscn,
        files: files(&made),
    })
}

/// A level named by hand that the image leaves out would draw nothing there.
fn absent_level(file: &str, scene: &Resolved, models: &ConsoleModels) -> Result<(), String> {
    for level in &models.left_out {
        let id = ModelId(asset_id(level));
        let names = |i: &DrawItem| {
            let of_lod = |l: &LodItem| matches!(l.draw, LodDraw::Model(m, _) if m == id);
            i.model.as_ref().is_some_and(|m| m.0 == id) || i.lod.iter().any(of_lod)
        };
        if let Some(i) = scene.items.iter().find(|i| names(i)) {
            return Err(format!(
                "scene `{file}`: `{}` draws `{level}`, which is no lighter than the level before \
                 it and is not in the image (name that one, or use `lod: Auto`)",
                i.name
            ));
        }
    }
    Ok(())
}

/// One untagged file where the tiers made the same bytes, else one a tier.
fn files(made: &[Products]) -> Vec<ConsoleFile> {
    type Of<'a> = (&'static str, &'a [u8], &'a [String]);
    // Logical name → what each tier made of it.
    let mut named: BTreeMap<&str, [Option<Of<'_>>; 2]> = BTreeMap::new();
    for (tier, products) in made.iter().enumerate().take(2) {
        for m in &products.models {
            named.entry(&m.name).or_default()[tier] = Some(("model", &m.tmdl, &m.groups));
        }
        for b in &products.blobs {
            named.entry(&b.name).or_default()[tier] = Some(("blob", &b.bytes, &b.groups));
        }
    }
    let mut out = Vec::new();
    for (name, [base, expanded]) in named {
        let file = |tier: Option<HwTier>, (kind, bytes, groups): Of<'_>| ConsoleFile {
            logical: name.to_string(),
            id: asset_id(name),
            kind,
            tier,
            bytes: bytes.to_vec(),
            groups: groups.to_vec(),
        };
        let one_tier = made.len() < 2;
        match (base, expanded) {
            (Some(b), _) if one_tier => out.push(file(None, b)),
            (Some(b), Some(e)) if b.1 == e.1 => out.push(file(None, b)),
            (b, e) => {
                out.extend(b.map(|b| file(Some(HwTier::Base), b)));
                out.extend(e.map(|e| file(Some(HwTier::Expanded), e)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::products::{GenModel, Kind};
    use trino_core::ModelId;

    fn made(models: &[(&str, u8)]) -> Products {
        Products {
            models: models
                .iter()
                .map(|&(name, byte)| GenModel {
                    name: name.to_string(),
                    id: ModelId(asset_id(name)),
                    kind: Kind::Cluster,
                    tmdl: vec![byte],
                    hash: 0,
                    groups: Vec::new(),
                    tris: 0,
                    from: 1,
                })
                .collect(),
            ..Products::default()
        }
    }

    #[test]
    fn equal_bytes_of_the_two_tiers_are_one_file() {
        let base = made(&[("a", 1), ("b", 2), ("c", 3)]);
        let expanded = made(&[("a", 1), ("b", 9), ("d", 4)]);
        let got: Vec<(String, Option<HwTier>, Vec<u8>)> = files(&[base.clone(), expanded])
            .into_iter()
            .map(|f| (f.logical, f.tier, f.bytes))
            .collect();
        let (base_tier, big) = (Some(HwTier::Base), Some(HwTier::Expanded));
        let want = [
            ("a", None, 1),
            ("b", base_tier, 2),
            ("b", big, 9),
            ("c", base_tier, 3),
            ("d", big, 4),
        ];
        let want = want.map(|(n, t, b)| (n.to_string(), t, vec![b]));
        assert_eq!(got, want);
        // A platform of one tier tags nothing.
        assert!(files(&[base]).iter().all(|f| f.tier.is_none()));
    }
}
