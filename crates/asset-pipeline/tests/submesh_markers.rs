//! Submeshes (`SUBM`, issue #177), model markers (`MRKR`) and per-joint
//! boxes (`JBND`, issue #180) in one model: the three sections written
//! together, read together, and each of them missing.

mod common;

use std::path::Path;

use common::Gltf;
use trino_asset_pipeline::{ModelOptions, bake_model};
use trino_core::Mesh;
use trino_core::render3d::tmdl_section;

/// A two-bone skinned model with two materials: `hero` has a primitive per
/// material (the root owns the wall's vertices, the arm the roof's) and the
/// empty `hand_socket` hangs under the arm bone.
fn write_rig(path: &Path, with_empty: bool) {
    let mut g = Gltf::new();
    let mut prims = Vec::new();
    for (k, (x, joint, material)) in [(0.0f32, 0u16, 0usize), (2.0, 1, 1)]
        .into_iter()
        .enumerate()
    {
        let pos = g.f32s(
            "VEC3",
            &[x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.1 * k as f32],
        );
        let nrm = g.f32s("VEC3", &[0.0, 0.0, 1.0].repeat(3));
        let idx = g.u16s("SCALAR", &[0, 1, 2]);
        let joints = g.u16s("VEC4", &[joint, 0, 0, 0].repeat(3));
        let weights = g.f32s("VEC4", &[1.0, 0.0, 0.0, 0.0].repeat(3));
        prims.push(format!(
            "{{\"attributes\": {{\"POSITION\": {pos}, \"NORMAL\": {nrm}, \"JOINTS_0\": {joints}, \"WEIGHTS_0\": {weights}}}, \"indices\": {idx}, \"material\": {material}}}"
        ));
    }
    #[rustfmt::skip]
    let ibm = g.f32s("MAT4", &[
        1.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 0.0,  0.0, 0.0, 1.0, 0.0,  0.0, 0.0, 0.0, 1.0,
        1.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 0.0,  0.0, 0.0, 1.0, 0.0,  -1.0, 0.0, 0.0, 1.0,
    ]);
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0, 2]}}],
"nodes": [
    {{"name": "root", "children": [1]}},
    {{"name": "arm", "translation": [1.0, 0.0, 0.0]{arm_children}}},
    {{"name": "hero", "mesh": 0, "skin": 0}}{socket}
],
"skins": [{{"joints": [0, 1], "inverseBindMatrices": {ibm}}}],
"materials": [{{"name": "wall"}}, {{"name": "roof"}}],
"meshes": [{{"primitives": [{}]}}]"#,
            prims.join(","),
            arm_children = if with_empty {
                r#", "children": [3]"#
            } else {
                ""
            },
            socket = if with_empty {
                r#",
    {"name": "hand_socket", "translation": [0.5, 0.2, 0.1]}"#
            } else {
                ""
            },
        ),
    );
}

fn bake(submeshes: bool, joint_bounds: bool, with_empty: bool) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.gltf");
    write_rig(&path, with_empty);
    let opts = ModelOptions {
        submeshes,
        joint_bounds,
        ..ModelOptions::default()
    };
    bake_model(&path, &opts).unwrap()
}

/// Where each section's tag starts in `blob`.
fn at(blob: &[u8], tag: &[u8; 4]) -> Option<usize> {
    tmdl_section(blob, tag).map(|b| b.as_ptr() as usize - blob.as_ptr() as usize - 8)
}

#[test]
fn the_three_sections_sit_in_one_file_in_a_fixed_order_and_read_back() {
    let blob = bake(true, true, true);
    let (skel, mrkr, jbnd, bnds, subm) = (
        at(&blob, b"SKEL").expect("SKEL"),
        at(&blob, b"MRKR").expect("MRKR"),
        at(&blob, b"JBND").expect("JBND"),
        at(&blob, b"BNDS").expect("BNDS"),
        at(&blob, b"SUBM").expect("SUBM"),
    );
    // The writer's order: the skeleton before the markers (which name its
    // joints), the boxes after them, the bounds and the ranges last.
    assert!(skel < mrkr && mrkr < jbnd && jbnd < bnds && bnds < subm);

    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.submesh_count(), 2);
    assert_eq!(mesh.submesh(0).unwrap().material, 0);
    assert_eq!(mesh.submesh(1).unwrap().material, 1);
    let m = mesh.marker("hand_socket").expect("the marker");
    assert_eq!(m.joint, Some(1), "it hangs under the arm bone");
    assert!(mesh.joint_bounds(0).is_some() && mesh.joint_bounds(1).is_some());

    // Each range is a triangle; the vertices are shared.
    assert_eq!(mesh.index_count, 6);
    for sel in [1u8, 2] {
        assert_eq!(mesh.with_submesh(sel).index_count, 3);
    }
}

#[test]
fn a_layout_keeps_the_ranges_and_the_markers_come_back_before_the_selection() {
    let blob = bake(true, true, true);
    let layout = Mesh::from_tmdl(&blob).unwrap().layout(&blob);
    assert_eq!(layout.submesh_count(), 2);
    // The way every renderer reads them: the layout, then the markers
    // from the blob, then (for a draw) the submesh.
    let whole = Mesh::from_layout(&blob, &layout).with_markers(&blob);
    assert_eq!(whole.marker("hand_socket").unwrap().joint, Some(1));
    assert!(whole.joint_bounds(1).is_some());
    let wall = whole.with_submesh(1);
    assert_eq!(wall.index_count, 3);
    assert_eq!(
        wall.marker("hand_socket").unwrap().joint,
        Some(1),
        "a submesh of a mesh that has its markers keeps them"
    );
    let rebuilt = Mesh::from_layout(&blob, &layout);
    assert_eq!(rebuilt.submesh_count(), 2, "the ranges are in the layout");
    assert!(
        rebuilt.marker("hand_socket").is_none(),
        "the markers are not"
    );
}

#[test]
fn each_section_can_be_missing_without_touching_the_others() {
    let full = bake(true, true, true);
    for (submeshes, joint_bounds, empty) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
        (false, false, true),
        (false, true, false),
        (true, false, false),
        (false, false, false),
    ] {
        let blob = bake(submeshes, joint_bounds, empty);
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(mesh.submesh_count(), if submeshes { 2 } else { 0 });
        assert_eq!(mesh.submesh_draws(), if submeshes { 2 } else { 1 });
        assert_eq!(mesh.marker("hand_socket").is_some(), empty);
        assert_eq!(mesh.joint_bounds(0).is_some(), joint_bounds);
        assert_eq!(at(&blob, b"SUBM").is_some(), submeshes);
        assert_eq!(at(&blob, b"MRKR").is_some(), empty);
        assert_eq!(at(&blob, b"JBND").is_some(), joint_bounds);
        assert!(blob.len() <= full.len());
    }
}

#[test]
fn a_blob_with_a_section_cut_out_still_reads_and_the_rest_is_unchanged() {
    let blob = bake(true, true, true);
    for tag in [b"SUBM", b"MRKR", b"JBND"] {
        let body = tmdl_section(&blob, tag).unwrap();
        let end = body.as_ptr() as usize - blob.as_ptr() as usize + body.len();
        let start = end - body.len() - 8;
        let cut = [&blob[..start], &blob[end..]].concat();
        let mesh = Mesh::from_tmdl(&cut).unwrap();
        assert_eq!(mesh.submesh_count() == 2, tag != b"SUBM");
        assert_eq!(mesh.marker("hand_socket").is_some(), tag != b"MRKR");
        assert_eq!(mesh.joint_bounds(0).is_some(), tag != b"JBND");
        // The vertices and indices before the sections are the same bytes.
        assert_eq!(&cut[..start], &blob[..start]);
    }
}

#[test]
fn a_range_past_the_indices_is_refused_whatever_the_other_sections_say() {
    let blob = bake(true, true, true);
    let body = tmdl_section(&blob, b"SUBM").unwrap();
    let off = body.as_ptr() as usize - blob.as_ptr() as usize;
    let mut bad = blob.clone();
    // Second record's index_count: the first record starts after the count.
    let rec = off + 4 + 36;
    bad[rec + 4..rec + 8].copy_from_slice(&30u32.to_le_bytes());
    assert!(Mesh::from_tmdl(&bad).is_err());
    // A marker section naming a joint the skeleton lacks is refused too.
    let mrkr = tmdl_section(&blob, b"MRKR").unwrap();
    let off = mrkr.as_ptr() as usize - blob.as_ptr() as usize;
    let mut bad = blob.clone();
    bad[off + 4] = 9; // first marker's joint
    assert!(Mesh::from_tmdl(&bad).is_err());
}
