//! What the first view of a scene holds (#415): the level, and not what would
//! keep it from being seen.

use trino_core::Vec3;

/// A box of the world, its sides along the axes.
#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    lo: [f32; 3],
    hi: [f32; 3],
}

/// A point farther than this many times where most of them are from their
/// middle, and [`SLACK`] beyond, was left behind.
const FAR: f32 = 8.0;
const SLACK: f32 = 20.0;
/// A shell (a sky, a box around the world) is this long across at least, this
/// many times what it holds, and one of this many largest things.
const SHELL: f32 = 40.0;
const SHELL_OVER: f32 = 4.0;
const SHELLS: usize = 4;

impl Aabb {
    pub fn point(p: Vec3) -> Self {
        let at = [p.x, p.y, p.z];
        Self { lo: at, hi: at }
    }

    pub fn add(&mut self, p: Vec3) {
        *self = self.with(Self::point(p));
    }

    fn with(self, other: Self) -> Self {
        Self {
            lo: [0, 1, 2].map(|k| self.lo[k].min(other.lo[k])),
            hi: [0, 1, 2].map(|k| self.hi[k].max(other.hi[k])),
        }
    }

    pub fn of(boxes: impl IntoIterator<Item = Self>) -> Option<Self> {
        boxes.into_iter().reduce(Self::with)
    }

    fn center(&self) -> Vec3 {
        let [x, y, z] = [0, 1, 2].map(|k| (self.lo[k] + self.hi[k]) * 0.5);
        Vec3::new(x, y, z)
    }

    fn across(&self) -> f32 {
        let [x, y, z] = [0, 1, 2].map(|k| self.hi[k] - self.lo[k]);
        (x * x + y * y + z * z).sqrt()
    }

    fn holds(&self, p: Vec3) -> bool {
        let at = [p.x, p.y, p.z];
        (0..3).all(|k| (self.lo[k]..=self.hi[k]).contains(&at[k]))
    }

    /// The sphere around it, of half a unit at least.
    pub fn sphere(&self) -> (Vec3, f32) {
        (self.center(), (self.across() * 0.5).max(0.5))
    }
}

/// Without those left far from all the others.
fn together(all: Vec<Aabb>) -> Vec<Aabb> {
    if all.len() < 3 {
        return all;
    }
    let middle = [0, 1, 2].map(|k| {
        let mut of: Vec<f32> = all.iter().map(|b| (b.lo[k] + b.hi[k]) * 0.5).collect();
        of.sort_by(f32::total_cmp);
        (of[(of.len() - 1) / 2] + of[of.len() / 2]) * 0.5
    });
    let middle = Vec3::new(middle[0], middle[1], middle[2]);
    let far = |b: &Aabb| {
        let d = b.center() - middle;
        d.dot(d).sqrt()
    };
    let mut ways: Vec<f32> = all.iter().map(far).collect();
    ways.sort_by(f32::total_cmp);
    let most = ways[(ways.len() - 1) * 3 / 4];
    all.into_iter()
        .filter(|b| far(b) <= most * FAR + SLACK)
        .collect()
}

/// Without the shells around the rest: the largest, each holding the middle of
/// what is left and many times as long.
fn inside(mut all: Vec<Aabb>) -> Vec<Aabb> {
    all.sort_by(|a, b| b.across().total_cmp(&a.across()));
    let shell = |k: &usize| {
        let rest = &all[k + 1..];
        let held = Aabb::of(rest.iter().copied()).filter(|_| rest.len() >= 2);
        held.is_some_and(|held| {
            let long = all[*k].across();
            long >= SHELL && long > held.across() * SHELL_OVER && all[*k].holds(held.center())
        })
    };
    let shells = (0..all.len().min(SHELLS)).rev().find(shell);
    all.split_off(shells.map_or(0, |k| k + 1))
}

/// The box of the level: `drawn` are those of its models, `points` where the
/// rest of it is. Shells and what was left far away are not in it, and a point
/// counts only by what is drawn when something is.
pub fn level(drawn: Vec<Aabb>, points: Vec<Vec3>) -> Option<Aabb> {
    let points = points.into_iter().map(Aabb::point);
    let Some(held) = Aabb::of(inside(together(drawn))) else {
        return Aabb::of(together(points.collect()));
    };
    let by = held.across() + SLACK;
    let near = Aabb {
        lo: held.lo.map(|v| v - by),
        hi: held.hi.map(|v| v + by),
    };
    let points = points.filter(|p| near.holds(p.center()));
    Aabb::of(points.chain([held]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(at: [f32; 3], half: f32) -> Aabb {
        let mut b = Aabb::point(Vec3::new(at[0] - half, at[1] - half, at[2] - half));
        b.add(Vec3::new(at[0] + half, at[1] + half, at[2] + half));
        b
    }

    fn three() -> Vec<Aabb> {
        [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 0.0, 4.0]]
            .map(|at| cube(at, 0.5))
            .into()
    }

    fn seen(drawn: Vec<Aabb>, points: &[[f32; 3]]) -> (Vec3, f32) {
        let points = points.iter().map(|p| Vec3::new(p[0], p[1], p[2]));
        level(drawn, points.collect()).expect("something").sphere()
    }

    #[test]
    fn a_sky_around_the_level_is_left_out() {
        let (center, radius) = seen(three(), &[]);
        for skies in [vec![300.0], vec![500.0, 450.0]] {
            let mut drawn = three();
            drawn.extend(skies.into_iter().map(|half| cube([0.0; 3], half)));
            assert_eq!(seen(drawn, &[]).1, radius);
        }
        assert!((center.x - 2.0).abs() < 0.01 && radius < 4.0);
        // A room around a few things is the level itself.
        let mut room = three();
        room.push(cube([2.0, 0.0, 2.0], 8.0));
        assert!(seen(room, &[]).1 > 10.0);
        // And so is the ground they stand on, however wide.
        let mut ground = Aabb::point(Vec3::new(-60.0, -1.0, -60.0));
        ground.add(Vec3::new(60.0, -0.5, 60.0));
        let mut level = three();
        level.push(ground);
        assert!(seen(level, &[]).1 > 60.0);
    }

    #[test]
    fn what_was_left_far_away_is_left_out() {
        let (_, radius) = seen(three(), &[]);
        // A point beside what is drawn counts; one far from it does not.
        assert!(seen(three(), &[[0.0, 12.0, 0.0]]).1 > radius);
        assert_eq!(seen(three(), &[[5000.0, 0.0, 0.0]]).1, radius);
        // A model forgotten far from the others.
        let mut drawn = three();
        drawn.push(cube([0.0, 0.0, 3000.0], 0.5));
        assert_eq!(seen(drawn, &[]).1, radius);
        // With nothing drawn the points are the level.
        let points = [
            [0.0; 3],
            [4.0, 0.0, 0.0],
            [8.0, 0.0, 0.0],
            [900.0, 0.0, 0.0],
        ];
        assert_eq!(seen(Vec::new(), &points).1, 4.0);
        assert!(level(Vec::new(), Vec::new()).is_none());
    }
}
