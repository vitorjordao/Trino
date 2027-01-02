//! `src/ground.tcol` is the drawn cobbles of the walkable stretch, cut from
//! `street_cobbles.glb`. `TRINO_BLESS=1 cargo test -p old-street --test ground`
//! rewrites it after the street changed.

use std::path::PathBuf;

use trino_asset_pipeline::collision::{load_triangles_with, to_tcol, weld};

/// The stretch a walk covers, along the street (z).
const STRETCH: std::ops::RangeInclusive<f32> = -14.0..=14.0;

#[test]
fn the_ground_is_the_drawn_cobbles() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let glb = dir.join("../../assets/shared/models/old_street/street_cobbles.glb");
    // The manifest's `mirror_x`: the mesh as it is drawn.
    let (positions, triangles) = load_triangles_with(&glb, true).unwrap();
    let cut: Vec<[u32; 3]> = triangles
        .iter()
        .copied()
        .filter(|t| {
            let z = t.iter().map(|&i| positions[i as usize][2]).sum::<f32>() / 3.0;
            STRETCH.contains(&z)
        })
        .collect();
    let (verts, tris) = weld(&positions, &cut);
    // Only the vertices the cut kept.
    let mut remap = vec![None; verts.len()];
    let mut used = Vec::new();
    let tris: Vec<[u32; 3]> = tris
        .iter()
        .map(|t| {
            t.map(|i| {
                *remap[i as usize].get_or_insert_with(|| {
                    used.push(verts[i as usize]);
                    used.len() as u32 - 1
                })
            })
        })
        .collect();
    assert!(tris.len() > 100, "{} triangles", tris.len());
    assert!(
        tris.len() <= 4096,
        "{} triangles: over the N64's cap",
        tris.len()
    );
    let bytes = to_tcol(&used, &tris).unwrap();
    let file = dir.join("src/ground.tcol");
    if std::env::var_os("TRINO_BLESS").is_some() {
        std::fs::write(&file, &bytes).unwrap();
    }
    assert!(
        std::fs::read(&file).is_ok_and(|b| b == bytes),
        "src/ground.tcol is stale: TRINO_BLESS=1 cargo test -p old-street --test ground \
         ({} triangles, {} bytes)",
        tris.len(),
        bytes.len()
    );
}
