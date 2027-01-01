//! Buildings on slopes (issue #370): the underside of a kit's foundation part
//! against the ground below it. The caller says which parts those are and
//! answers where the ground is.

use trino_core::Vec3;

/// A foundation may stand this far above the ground and still count as on it.
pub const FLOAT: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Footing {
    /// Every corner is at or under the ground.
    Grounded,
    /// A corner is `by` meters above the ground under it.
    Floats { by: f32, at: Vec3 },
    /// There is no ground under any corner.
    NoGround,
}

/// The four corners of the footprint at the model's lowest point, in the
/// world: `half` is half the footprint's width and depth, `lowest` the
/// model's lowest y in its own space.
pub fn corners(matrix: &trino_core::Mat34, half: [f32; 2], lowest: f32) -> [Vec3; 4] {
    let [x, z] = half;
    [(-x, -z), (x, -z), (x, z), (-x, z)]
        .map(|(x, z)| matrix.transform_point(Vec3::new(x, lowest, z)))
}

/// `ground` is the height of the highest ground under a point, `None` where
/// there is none.
pub fn footing(corners: &[Vec3], ground: &dyn Fn(Vec3) -> Option<f32>) -> Footing {
    let mut seen = false;
    let mut worst: Option<(f32, Vec3)> = None;
    for &c in corners {
        let Some(y) = ground(c) else {
            continue;
        };
        seen = true;
        let by = c.y - y;
        if by > FLOAT && worst.is_none_or(|w| by > w.0) {
            worst = Some((by, c));
        }
    }
    match worst {
        Some((by, at)) => Footing::Floats { by, at },
        None if seen => Footing::Grounded,
        None => Footing::NoGround,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Mat34;

    #[test]
    fn a_foundation_floats_where_the_ground_falls_away() {
        // A 20 degree slope along x.
        let slope = |p: Vec3| Some(p.x * 0.36397);
        let deep = corners(&Mat34::IDENTITY, [1.5, 1.5], -4.0);
        assert_eq!(footing(&deep, &slope), Footing::Grounded);
        let shallow = corners(&Mat34::IDENTITY, [1.5, 1.5], -0.25);
        match footing(&shallow, &slope) {
            Footing::Floats { by, at } => {
                assert!((by - 0.296).abs() < 0.01, "{by}");
                assert!(at.x < 0.0);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(footing(&deep, &|_| None), Footing::NoGround);
    }
}
