//! MEASUREMENT ONLY (package 7, not committed): the lawn of `foliage_bench`
//! as a TFOL for the web bench.
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::bake_model_tmdl;
use trino_core::render3d::Mesh;
use trino_core::{Mat34, Vec3};
use trino_scene::foliage::{Area, FoliageRules, Hit, ScatterWorld, encode, rules_path, scatter};

struct Flat;

impl ScatterWorld for Flat {
    fn ground(&self, _x: f32, _z: f32, top: f32, bottom: f32) -> Option<Hit> {
        (top >= 0.0 && bottom <= 0.0).then_some(Hit {
            y: 0.0,
            normal: Vec3::new(0.0, 1.0, 0.0),
        })
    }
    fn keep_off(&self, _: Vec3, _: &[String], _: f32) -> bool {
        false
    }
    fn indoors(&self, _: Vec3) -> bool {
        false
    }
}

#[test]
fn write_the_lawn() {
    let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let assets = root.join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let text = std::fs::read_to_string(root.join(rules_path("foliage/lawn").unwrap())).unwrap();
    let rules = FoliageRules::from_ron(&text).unwrap();
    let mut radius = Vec::new();
    for species in &rules.species {
        let name = species.model.strip_prefix("models/").unwrap();
        let file = assets.join("shared").join(&manifest.models[name].file);
        let tmdl = bake_model_tmdl(&file).unwrap();
        let (centre, reach) = Mesh::from_tmdl(&tmdl).unwrap().bounds().unwrap();
        radius.push(centre.dot(centre).sqrt() + reach);
    }
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [60.0, 2.0, 60.0],
    };
    let got = scatter(&rules, &area, 1.0, None, &Flat, usize::MAX).unwrap();
    let blob = encode(&rules, &got.plants, &radius);
    println!("lawn: {} plants, {} bytes", got.plants.len(), blob.len());
    std::fs::write(root.join("apps/web/src/bench_lawn.tfol"), blob).unwrap();
}
