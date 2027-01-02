//! A mesh floor is no higher than what of the triangle is under the footprint
//! (issue #375), on the float mesh and the fixed-point one.

use trino_core::physics::{
    Box3, Fx, FxMesh, FxNode, FxTri, MeshCollider, MeshInstance, MeshQuery, Scalar, V3, tcol_bytes,
    write_tcol,
};
use trino_core::{Mat34, Vec3};

/// The highest support under the footprint `min..max` (x, z) of a mesh of one
/// triangle, float and fixed.
fn supports(tri: [Vec3; 3], min: (f32, f32), max: (f32, f32)) -> (f32, f32) {
    let mut bytes = vec![0u8; tcol_bytes(3, 1)];
    let mut order = [0u32; 1];
    let n = write_tcol(&tri, &[[0, 2, 1]], &mut order, &mut bytes).unwrap();
    let mesh = MeshInstance::new(MeshCollider::parse(&bytes[..n]).unwrap(), Mat34::IDENTITY);
    let foot = Box3::new(V3::new(min.0, -1.0, min.1), V3::new(max.0, 2.0, max.1));
    let float = mesh.support(&foot, 2.0, 0.5).expect("a floor").height;
    let (nt, nn) = FxMesh::size(&mesh);
    let (mut tris, mut nodes) = (vec![FxTri::default(); nt], vec![FxNode::default(); nn]);
    let fixed = FxMesh::build(&mesh, &mut tris, &mut nodes).unwrap();
    let f = Fx::from_f32;
    let foot = Box3::new(
        V3::new(f(min.0), f(-1.0), f(min.1)),
        V3::new(f(max.0), f(2.0), f(max.1)),
    );
    let fixed = fixed.support(&foot, f(2.0), 0.5).expect("a floor").height;
    (float, fixed.to_f32())
}

/// The height is 0.2 (2x + z), on the half of the unit square below the
/// diagonal.
const TRI: [Vec3; 3] = [
    Vec3::new(0.0, 0.0, 0.0),
    Vec3::new(1.0, 0.4, 0.0),
    Vec3::new(0.0, 0.2, 1.0),
];

#[test]
fn a_corner_past_the_diagonal_is_no_floor() {
    // The uphill corner (0.5, 0.9) is within the triangle's XZ bounds and off
    // the triangle: the plane there is at 0.38, the triangle under the
    // footprint no higher than 0.30.
    let (float, fixed) = supports(TRI, (0.2, 0.3), (0.5, 0.9));
    assert!((float - 0.30).abs() < 0.001, "float: {float}");
    assert!((fixed - 0.30).abs() < 0.002, "fixed: {fixed}");
}

#[test]
fn a_corner_on_the_triangle_is_the_planes_height() {
    let (float, fixed) = supports(TRI, (0.1, 0.1), (0.3, 0.4));
    assert!((float - 0.20).abs() < 0.001, "float: {float}");
    assert!((fixed - 0.20).abs() < 0.002, "fixed: {fixed}");
}
