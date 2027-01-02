//! The consoles' palette wall (`assets/`, `tools/palette_wall.py`, ADR 0123):
//! the bake gives its squares the colors `castle64::surface_palette`'s
//! console picture expects, and the PC holds nothing of it.

use std::path::PathBuf;

use trino_asset_pipeline::{Manifest, Platform, palette::PaletteMemo, resolve_source};
use trino_core::render3d::Mesh;

const WALL: &str = "selftest_palette";
const PALETTE: &str = "surfaces/selftest-console";

#[test]
fn the_consoles_bake_their_wall_in_mean_colors_and_the_pc_leaves_the_palette_out() {
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let decl = &manifest.models[WALL];
    for platform in [Platform::Pc, Platform::Web] {
        assert!(!decl.bakes_for(platform));
        assert!(!manifest.palette_bakes_for(PALETTE, platform));
    }
    for platform in [Platform::N64, Platform::N3ds] {
        let opts = manifest
            .model_options(&assets, platform, WALL, decl, &PaletteMemo::default())
            .unwrap();
        let source = resolve_source(&assets, platform, &decl.file).unwrap();
        let blob = trino_asset_pipeline::model::bake_model(&source, &opts).unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert!(mesh.surf_palette().is_none(), "{platform:?} holds no SURF");
        // A square's color and color slot, by its place: +X is the picture's
        // right.
        let mut squares = std::collections::BTreeMap::new();
        for i in 0..mesh.vertex_count {
            let column = (mesh.position(i).x / 0.32 + 2.0).round() as i32;
            let slot = mesh.slot(i);
            let c = mesh.color(i);
            let got = *squares.entry(column).or_insert(([c.r, c.g, c.b], slot));
            assert_eq!(got, ([c.r, c.g, c.b], slot), "a square is one color");
        }
        // The first square is in the tint group: the others in none.
        let want = [
            (0, ([224, 224, 224], 1)),
            (1, ([200, 96, 48], 0)),
            (2, ([64, 168, 80], 0)),
            (3, ([120, 58, 29], 0)),
            (4, ([24, 63, 30], 0)),
        ];
        assert_eq!(Vec::from_iter(squares), want, "{platform:?}");
    }
}
