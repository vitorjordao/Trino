//! Issue #374: a glTF custom attribute `_FLUTTER` bakes into the TMDL `FLUT`
//! section, each value staying with its vertex through the bake's
//! vertex-cache reordering; files without it bake as before.

mod common;

use std::path::Path;

use common::*;
use trino_asset_pipeline::{ModelOptions, bake_model};
use trino_core::Mesh;

/// Two triangles listed high vertices first, so the bake renumbers them, and
/// a third without the attribute. Vertex `k` sits at x = k.
fn write(path: &Path, masked: bool) {
    let mut g = Gltf::new();
    let pos = |xs: std::ops::Range<usize>| -> Vec<f32> {
        xs.flat_map(|k| [k as f32, (k % 2) as f32, 0.0]).collect()
    };
    let p0 = g.f32s("VEC3", &pos(0..6));
    let n0 = g.f32s("VEC3", &[0.0, 0.0, 1.0].repeat(6));
    let i0 = g.u16s("SCALAR", &[5, 3, 4, 0, 1, 2]);
    let p1 = g.f32s("VEC3", &pos(6..9));
    let n1 = g.f32s("VEC3", &[0.0, 0.0, 1.0].repeat(3));
    let leaf = if masked {
        let a = g.f32s("SCALAR", &[0.0, 0.25, 0.5, 0.75, 1.0, 2.0]);
        format!(r#", "_FLUTTER": {a}"#)
    } else {
        String::new()
    };
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0, 1]}}],
"nodes": [{{"mesh": 0}}, {{"mesh": 1}}],
"meshes": [
  {{"primitives": [{{"attributes": {{"POSITION": {p0}, "NORMAL": {n0}{leaf}}}, "indices": {i0}}}]}},
  {{"primitives": [{{"attributes": {{"POSITION": {p1}, "NORMAL": {n1}}}}}]}}
]"#
        ),
    );
}

#[test]
fn the_flutter_mask_follows_its_vertex_and_is_absent_without_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("leaf.gltf");
    write(&path, true);
    let blob = bake_model(&path, &ModelOptions::default()).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    // 0..=254; past 1 is held, and a part without it shakes fully.
    let wanted = [0, 64, 128, 191, 254, 254, 254, 254, 254];
    for i in 0..mesh.vertex_count {
        let k = mesh.position(i).x.round() as usize;
        assert_eq!(mesh.flutter(i), Some(wanted[k]), "vertex {k}");
    }
    write(&path, false);
    let plain = bake_model(&path, &ModelOptions::default()).unwrap();
    assert!(!plain.windows(4).any(|w| w == b"FLUT"));
    assert_eq!(Mesh::from_tmdl(&plain).unwrap().flutter(0), None);
    // The mask is nine bytes and its header more, nothing else.
    assert_eq!(blob.len(), plain.len() + 8 + 9);
}
