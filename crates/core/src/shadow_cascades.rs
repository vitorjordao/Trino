//! Cascades of the sun's shadow map ([`crate::ShadowSettings::cascades`],
//! ADR 0135): the [`crate::shadow::ShadowTier::Map`] tier splits its
//! distance into up to [`MAX_CASCADES`] parts of the view, each with a box
//! from the light of its own, so the ground near the camera gets small
//! texels without giving up the far ground.
//!
//! A pixel takes its cascade by view depth. Each one also covers the last
//! [`BLEND`] of the one before, and the two are mixed there, so no line
//! shows where they meet; the last one fades out as one map does.
//!
//! Here: where the splits fall, each part's box and the lookup the shaders
//! follow. One cascade is [`crate::shadow::map_fit`] and
//! [`ShadowLookup::visibility`], bit for bit.

use crate::lit::{ShadowLookup, smoothstep};
use crate::math::Vec3;
use crate::render3d::Camera3;
use crate::shadow::{ShadowMapFit, box_fit, light_axes, slice_sphere};

/// Most maps a frame's distance is split into.
pub const MAX_CASCADES: usize = 4;

/// The share of a cascade's own depth, at its far end, over which the next
/// one is mixed in.
pub const BLEND: f32 = 0.15;

/// How much wider than its part of the view a far cascade's box is, so the
/// renderer can keep it while the camera moves inside the margin.
pub const FAR_MARGIN: f32 = 1.2;

/// Where each cascade's part of the view starts and ends, view depths.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Splits {
    pub count: usize,
    /// Where cascade `i` must reach from: `end[i - 1]` less that one's band.
    pub start: [f32; MAX_CASCADES],
    /// Where cascade `i` hands over to the next; the last one's is the
    /// shadow distance.
    pub end: [f32; MAX_CASCADES],
}

impl Splits {
    /// `count` parts (1..=[`MAX_CASCADES`]) of `0..distance` for a camera
    /// whose near plane is at `near`, their ends between evenly spaced
    /// (`split` 0) and logarithmic (1).
    pub fn new(near: f32, distance: f32, count: u32, split: f32) -> Splits {
        let count = (count.max(1) as usize).min(MAX_CASCADES);
        let far = distance.max(1.0);
        let near = near.clamp(Camera3::NEAR_MIN, far * 0.5);
        let mut s = Splits {
            count,
            ..Splits::default()
        };
        let mut from = 0.0;
        for i in 0..count {
            let end = if i + 1 == count {
                far
            } else {
                let p = (i + 1) as f32 / count as f32;
                let even = near + (far - near) * p;
                let log = near * crate::post::pow(far / near, p);
                even + (log - even) * split
            };
            s.end[i] = end;
            if i + 1 < count {
                s.start[i + 1] = end - BLEND * (end - from);
            }
            from = end;
        }
        s
    }

    /// The shadow distance.
    pub fn distance(&self) -> f32 {
        self.end[self.count.max(1) - 1]
    }

    /// The cascade a point at view depth `z` reads, and the share of the
    /// next one mixed into it (0 outside the band where they meet).
    pub fn at(&self, z: f32) -> (usize, f32) {
        let last = self.count.max(1) - 1;
        let mut i = 0;
        while i < last && z >= self.end[i] {
            i += 1;
        }
        if i < last && z > self.start[i + 1] {
            let band = self.end[i] - self.start[i + 1];
            (i, (z - self.start[i + 1]) / band)
        } else {
            (i, 0.0)
        }
    }

    /// The sphere around cascade `i`'s part of `camera`'s view: its world
    /// center and radius.
    pub fn sphere(&self, camera: &Camera3, aspect: f32, i: usize) -> (Vec3, f32) {
        let (t, radius) = slice_sphere(camera.fov_y, aspect, self.start[i], self.end[i]);
        let forward = (camera.target - camera.eye).normalized();
        (camera.eye + forward * t, radius)
    }

    /// How much wider than its sphere cascade `i`'s box is drawn.
    pub fn margin(&self, i: usize) -> f32 {
        if i == 0 { 1.0 } else { FAR_MARGIN }
    }

    /// Cascade `i`'s box from `light` for a `size`² map
    /// ([`crate::shadow::map_fit`] for its part of the view). `None` without
    /// a light direction or a size.
    pub fn fit(
        &self,
        camera: &Camera3,
        aspect: f32,
        light: Vec3,
        size: u16,
        casters: &[(Vec3, f32)],
        i: usize,
    ) -> Option<ShadowMapFit> {
        let axes = light_axes(light)?;
        if size == 0 {
            return None;
        }
        let (center, radius) = self.sphere(camera, aspect, i);
        Some(box_fit(
            axes,
            center,
            radius * self.margin(i),
            size,
            casters,
        ))
    }

    /// One texel of each cascade's map of `size`², world units (0 past
    /// [`count`](Self::count)), for a vertical field of view of `fov_y`
    /// radians.
    pub fn texels(&self, fov_y: f32, aspect: f32, size: u16) -> [f32; MAX_CASCADES] {
        let mut out = [0.0; MAX_CASCADES];
        for (i, texel) in out.iter_mut().enumerate().take(self.count) {
            let (_, radius) = slice_sphere(fov_y, aspect, self.start[i], self.end[i]);
            *texel = 2.0 * radius * self.margin(i) / size.max(1) as f32;
        }
        out
    }
}

/// The tiles of the atlas `count` cascades share: columns and rows.
pub const fn atlas(count: usize) -> (u32, u32) {
    match count {
        0 | 1 => (1, 1),
        2 => (2, 1),
        _ => (2, 2),
    }
}

/// How a pixel reads the cascades: [`ShadowLookup`] per map, taken by view
/// depth.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CascadeLookup {
    pub splits: Splits,
    /// Per cascade; [`ShadowLookup::distance`] is not read (the splits have
    /// it).
    pub look: [ShadowLookup; MAX_CASCADES],
}

impl CascadeLookup {
    /// How much of the sun reaches the point `pos` of unit normal `n` at
    /// view depth `z`, 0..1, for a shadow of `strength`. `depth(c, x, y)` is
    /// cascade `c`'s texel (1 where nothing casts).
    pub fn visibility(
        &self,
        pos: Vec3,
        n: Vec3,
        to_sun: Vec3,
        z: f32,
        strength: f32,
        depth: &dyn Fn(usize, i32, i32) -> f32,
    ) -> f32 {
        let ndl = n.dot(to_sun);
        let distance = self.splits.distance();
        if ndl <= 0.0 || z >= distance || strength <= 0.0 {
            return 1.0;
        }
        let last = self.splits.count.max(1) - 1;
        // The share of the compares that fail in cascade `c`, or in the
        // first after it whose box holds the point.
        let blocked = |mut c: usize| loop {
            match self.look[c].blocked(pos, n, ndl, &|x, y| depth(c, x, y)) {
                // The last map fades out toward its edge, as one map does.
                Some((b, edge)) if c == last => break b * (1.0 - smoothstep(0.9, 1.0, edge)),
                Some((b, _)) => break b,
                None if c < last => c += 1,
                None => break 0.0,
            }
        };
        let (i, w) = self.splits.at(z);
        let mut b = blocked(i);
        if w > 0.0 {
            b += (blocked(i + 1) - b) * w;
        }
        let fade = ((distance - z) / (0.2 * distance)).clamp(0.0, 1.0);
        1.0 - strength.clamp(0.0, 1.0) * b * fade
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::map_fit;

    const ASPECT: f32 = 16.0 / 9.0;

    fn camera(eye: Vec3, target: Vec3) -> Camera3 {
        Camera3 {
            eye,
            target,
            ..Camera3::DEFAULT
        }
    }

    #[test]
    fn the_splits_cover_the_distance_in_order() {
        for count in 1..=4 {
            for split in [0.0, 0.5, 0.75, 1.0] {
                let s = Splits::new(0.1, 200.0, count, split);
                assert_eq!(s.count, count as usize);
                assert_eq!(s.distance(), 200.0);
                assert_eq!(s.start[0], 0.0);
                for i in 1..s.count {
                    assert!(s.end[i] > s.end[i - 1], "{s:?}");
                    assert!(s.start[i] < s.end[i - 1], "{s:?}");
                    // The band of one never reaches back into the one before.
                    assert!(i + 1 == s.count || s.start[i + 1] >= s.end[i - 1]);
                }
            }
        }
        // Even and logarithmic ends.
        let even = Splits::new(1.0, 101.0, 2, 0.0);
        assert!((even.end[0] - 51.0).abs() < 1e-3, "{even:?}");
        let log = Splits::new(1.0, 100.0, 2, 1.0);
        assert!((log.end[0] - 10.0).abs() < 1e-3, "{log:?}");
        assert_eq!(Splits::new(0.1, 40.0, 9, 0.5).count, MAX_CASCADES);
        assert_eq!(Splits::new(0.1, 40.0, 0, 0.5).count, 1);
    }

    #[test]
    fn the_blend_is_continuous_over_depth() {
        let s = Splits::new(0.1, 200.0, 4, 0.75);
        let value = |z: f32| {
            let (i, w) = s.at(z);
            i as f32 + w
        };
        let mut last = value(0.0);
        let mut z = 0.0;
        while z < 210.0 {
            z += 0.01;
            let v = value(z);
            assert!(v >= last - 1e-5 && v - last < 0.05, "at {z}: {last} to {v}");
            last = v;
        }
        assert_eq!(s.at(500.0), (3, 0.0));
    }

    /// Every point of the view a cascade is asked about is inside its box,
    /// with the margin of a far cascade left over.
    #[test]
    fn a_cascade_box_holds_what_reads_it() {
        let lights = [
            Vec3::new(0.35, -0.8, 0.45),
            Vec3::new(-0.9, -0.15, 0.1),
            Vec3::new(0.0, -1.0, 0.0),
        ];
        let cam = camera(Vec3::new(3.0, 1.7, -2.0), Vec3::new(10.0, 0.5, 30.0));
        let forward = (cam.target - cam.eye).normalized();
        let right = Vec3::new(0.0, 1.0, 0.0).cross(forward).normalized();
        let up = forward.cross(right);
        let half = cam.fov_y * 0.5;
        let ty = crate::math3d::sin(half) / crate::math3d::cos(half);
        let s = Splits::new(cam.near_plane(), 200.0, 3, 0.75);
        for light in lights {
            let fits: [_; 3] =
                core::array::from_fn(|i| s.fit(&cam, ASPECT, light, 2048, &[], i).unwrap());
            for step in 0..2000 {
                let z = 200.0 * step as f32 / 2000.0;
                let (i, w) = s.at(z);
                for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    let p =
                        cam.eye + forward * z + right * (sx * ty * ASPECT * z) + up * (sy * ty * z);
                    for c in [i, if w > 0.0 { i + 1 } else { i }] {
                        let m = fits[c].matrix.transform_point(p);
                        let edge = m.x.abs().max(m.y.abs());
                        // A texel of the snap, no more.
                        let most = 1.0 / s.margin(c) + 2.0 / 2048.0;
                        assert!(edge <= most, "cascade {c} at {z}: {edge}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_box_moves_in_whole_texels() {
        let light = Vec3::new(0.35, -0.8, 0.45);
        let s = Splits::new(0.1, 200.0, 3, 0.75);
        let at = |dx: f32| {
            let cam = camera(Vec3::new(dx, 1.7, 0.0), Vec3::new(dx, 1.0, 10.0));
            core::array::from_fn::<_, 3, _>(|i| s.fit(&cam, ASPECT, light, 1024, &[], i).unwrap())
        };
        let first = at(0.0);
        for step in 1..40 {
            let now = at(step as f32 * 0.013);
            for (a, b) in first.iter().zip(&now) {
                // The same size, and the same grid of texels over the world.
                assert_eq!(a.texel, b.texel);
                let p = Vec3::new(2.0, 0.0, 8.0);
                let (ma, mb) = (a.matrix.transform_point(p), b.matrix.transform_point(p));
                for d in [ma.x - mb.x, ma.y - mb.y] {
                    let texels = d * 512.0;
                    assert!((texels - texels.round()).abs() < 0.02, "{texels} texels");
                }
            }
        }
    }

    #[test]
    fn one_cascade_is_one_map() {
        let cam = camera(Vec3::new(0.0, 3.0, -8.0), Vec3::ZERO);
        let light = Vec3::new(0.35, -0.8, 0.45);
        let casters = [(Vec3::new(0.0, 2.0, 0.0), 1.0)];
        let s = Splits::new(cam.near_plane(), 40.0, 1, 0.75);
        let one = map_fit(&cam, ASPECT, light, 40.0, 1024, &casters).unwrap();
        assert_eq!(s.fit(&cam, ASPECT, light, 1024, &casters, 0), Some(one));
        let look = ShadowLookup::new(&one, 1024, 128, 3, 40.0);
        let many = CascadeLookup {
            splits: s,
            look: [look; MAX_CASCADES],
        };
        // A caster over the ground around the origin, near the light.
        let m = one.matrix.transform_point(Vec3::ZERO);
        let (cx, cy) = (
            ((m.x * 0.5 + 0.5) * 1024.0) as i32,
            ((0.5 - m.y * 0.5) * 1024.0) as i32,
        );
        let depth = |x: i32, y: i32| {
            if (x - cx).abs() < 60 && (y - cy).abs() < 60 {
                0.1
            } else {
                1.0
            }
        };
        let (n, to_sun) = (Vec3::new(0.0, 1.0, 0.0), -light.normalized());
        let mut dark = 0;
        for i in -60..60 {
            let p = Vec3::new(i as f32 * 0.05, 0.0, i as f32 * 0.07);
            let z = (p - cam.eye).dot((cam.target - cam.eye).normalized());
            let a = look.visibility(p, n, to_sun, z, 0.6, &depth);
            let b = many.visibility(p, n, to_sun, z, 0.6, &|_, x, y| depth(x, y));
            assert_eq!(a, b, "at {p:?}");
            dark += u32::from(a < 0.9);
        }
        assert!(dark > 5, "the test crosses the shadow: {dark}");
    }

    #[test]
    fn near_texels_shrink_with_more_cascades() {
        let fov = Camera3::DEFAULT.fov_y;
        let texel = |n| Splits::new(0.1, 200.0, n, 0.75).texels(fov, ASPECT, 2048);
        // One map over 200 m: 23 cm a texel. Three: 2 cm near the camera.
        assert!((texel(1)[0] - 0.2298).abs() < 0.01, "{:?}", texel(1));
        assert!(texel(3)[0] < 0.025, "{:?}", texel(3));
        assert!(texel(3)[0] < texel(2)[0] && texel(4)[0] < texel(3)[0]);
        assert_eq!(texel(2)[2], 0.0);
        assert_eq!(
            (atlas(1), atlas(2), atlas(3), atlas(4)),
            ((1, 1), (2, 1), (2, 2), (2, 2))
        );
    }
}
