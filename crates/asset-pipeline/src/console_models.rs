//! The models of a console's image (`cargo xtask build n64|3ds`), each baked
//! once: their bytes, and what the image's scenes are told of them.

use std::collections::BTreeMap;
use std::path::Path;

use trino_core::HwTier;

use crate::model::{ModelFacts, ModelSources, platform_boxes};
use crate::{Manifest, Platform};

/// A model the image holds.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleModel {
    /// `models/<name>`.
    pub logical: String,
    pub id: u32,
    /// `None`: every console loads it ([`crate::tier::model_tier`]).
    pub tier: Option<HwTier>,
}

pub struct ConsoleModels {
    /// In name order.
    pub models: Vec<ConsoleModel>,
    /// Their TMDL by logical path: what the scenes' products are made from
    /// (issue #381) as well.
    pub blobs: BTreeMap<String, Vec<u8>>,
    /// For all the image's scenes
    /// ([`console_scene`](crate::products::console_scene)).
    pub facts: ModelFacts,
    /// The levels of detail left out, which `lod: Auto` never draws: no
    /// lighter than what is drawn before them (issue #376). In the image
    /// they would take room, and memory once their group loads.
    pub left_out: Vec<String>,
}

/// Bake the models of `platform`'s image, graded as it grades them.
pub fn bake(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
) -> Result<ConsoleModels, String> {
    let models: Vec<_> = manifest
        .models
        .iter()
        // A model only the expanded tier names is in the image too, loaded
        // on that hardware only (issue #54).
        .filter_map(|(name, d)| Some((name, d, crate::tier::model_tier(d, platform)?)))
        .collect();
    let sources = ModelSources::new(manifest, models.iter().map(|(n, ..)| n.as_str()));
    let threads = crate::par::default_threads();
    // One read of each surface palette: a console's colors are its means.
    let palettes = crate::palette::PaletteMemo::default();
    let baked = crate::par::map_ordered(threads, &models, |(name, decl, _)| {
        let made = || {
            let source = crate::resolve_source(assets_root, platform, &decl.file)?;
            let mut opts =
                manifest.model_options(assets_root, platform, name, decl, &palettes)?;
            // A `grading` LUT is baked into its colors here (issue #64).
            opts.grading =
                manifest.console_grading(assets_root, platform, decl.grading.as_deref())?;
            sources.bake(manifest, name, &source, &opts)
        };
        let made = made();
        sources.done(manifest, name);
        made
    });
    let mut own = ModelFacts::default();
    let mut blobs = BTreeMap::new();
    for ((name, decl, _), made) in models.iter().zip(baked) {
        let (blob, error) = made?;
        let logical = format!("models/{name}");
        own.add(
            &logical,
            decl,
            &crate::record::UnitBake::of_model(&blob, error),
        );
        blobs.insert(logical, blob);
    }
    own.settle();
    let mut out = ConsoleModels {
        models: Vec::new(),
        blobs,
        facts: platform_boxes(assets_root, manifest, platform).with_levels(&own),
        left_out: Vec::new(),
    };
    // A model of another platform has its levels too: `lod: Auto` on it says
    // nothing here, where neither is drawn.
    for (name, _) in manifest.models.iter().filter(|(_, d)| d.lods.is_some()) {
        let logical = format!("models/{name}");
        out.facts.lods.entry(logical).or_default();
    }
    for (name, _, tier) in models {
        let logical = format!("models/{name}");
        if own.is_idle_level(&logical) {
            out.blobs.remove(&logical);
            out.left_out.push(logical);
            continue;
        }
        out.models.push(ConsoleModel {
            id: trino_core::asset_id(&logical),
            logical,
            tier,
        });
    }
    Ok(out)
}
