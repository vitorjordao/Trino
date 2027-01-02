//! What the floor tests share.

use trino_core::Vec3;

/// The highest floor of `floor`'s triangles at (x, z) that is no higher than `up_to`.
pub fn height(floor: &[[Vec3; 3]], x: f32, z: f32, up_to: f32) -> Option<f32> {
    floor
        .iter()
        .filter_map(|[a, b, c]| {
            let d = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
            if d.abs() < 1e-9 {
                return None;
            }
            let u = ((b.z - c.z) * (x - c.x) + (c.x - b.x) * (z - c.z)) / d;
            let v = ((c.z - a.z) * (x - c.x) + (a.x - c.x) * (z - c.z)) / d;
            let w = 1.0 - u - v;
            (u >= -1e-5 && v >= -1e-5 && w >= -1e-5).then_some(u * a.y + v * b.y + w * c.y)
        })
        .filter(|&y| y <= up_to)
        .reduce(f32::max)
}
