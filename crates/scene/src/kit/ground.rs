//! Buildings on slopes (issue #370): the underside of a kit's foundation part,
//! which `scene check` holds against the ground below it.

use trino_core::Vec3;

/// A foundation may stand this far above the ground and still count as on it.
pub const FLOAT: f32 = 0.05;

/// The four corners of the footprint at the model's lowest point, in the
/// world: `half` is half the footprint's width and depth, `lowest` the
/// model's lowest y in its own space.
pub fn corners(matrix: &trino_core::Mat34, half: [f32; 2], lowest: f32) -> [Vec3; 4] {
    let [x, z] = half;
    [(-x, -z), (x, -z), (x, z), (-x, z)]
        .map(|(x, z)| matrix.transform_point(Vec3::new(x, lowest, z)))
}
