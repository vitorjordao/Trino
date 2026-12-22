//! [`Trail`]: the places a moving point has been, kept for a lifetime.

use super::Strand;
use crate::math::Vec3;

/// What a trail's width curve and gradient are read against.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Along {
    /// The fraction of the trail's length, from the newest point (0) to the
    /// oldest (1): a trail that has stopped growing shrinks and keeps its
    /// whole gradient over what is left.
    Length,
    /// The fraction of the lifetime each point has lived: the gradient's end
    /// is reached exactly when a point expires, however long the trail is.
    Age,
}

/// How a [`Trail`] behaves (a `TrailRenderer`'s settings).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TrailConfig {
    /// Seconds a point lives. Not above 0: nothing is kept.
    pub lifetime: f32,
    /// A new point is kept once the followed position is this far (units)
    /// from the last kept one. 0 keeps one every [`Trail::update`].
    pub min_vertex_distance: f32,
    /// Whether new points are added; false lets the trail run out.
    pub emitting: bool,
    pub along: Along,
}

impl TrailConfig {
    /// One second, a point every 0.1 units, emitting, along the length.
    pub const DEFAULT: TrailConfig = TrailConfig {
        lifetime: 1.0,
        min_vertex_distance: 0.1,
        emitting: true,
        along: Along::Length,
    };
}

impl Default for TrailConfig {
    fn default() -> Self {
        TrailConfig::DEFAULT
    }
}

#[derive(Clone, Copy)]
struct Kept {
    position: Vec3,
    /// Seconds since it was kept.
    age: f32,
}

/// The trail of a moving point, with room for `N` kept points (the oldest is
/// dropped when it is full). Its [`Strand`] runs from the live position
/// (parameter 0) back to the oldest kept point.
///
/// `update` once per frame with the frame's `dt` and the point's new
/// position. Moving the point somewhere it did not travel to (a teleport, a
/// respawn) needs [`clear`](Trail::clear), or the trail draws a line across
/// the jump; so does turning `emitting` back on while old points remain.
#[derive(Clone, Debug)]
pub struct Trail<const N: usize> {
    pub config: TrailConfig,
    kept: [Kept; N],
    /// Index of the oldest kept point.
    first: usize,
    count: usize,
    live: Option<Vec3>,
}

impl core::fmt::Debug for Kept {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?} @ {}s", self.position, self.age)
    }
}

impl<const N: usize> Trail<N> {
    pub const fn new(config: TrailConfig) -> Trail<N> {
        Trail {
            config,
            kept: [Kept {
                position: Vec3::ZERO,
                age: 0.0,
            }; N],
            first: 0,
            count: 0,
            live: None,
        }
    }

    /// Forget every point, the live position too.
    pub fn clear(&mut self) {
        self.first = 0;
        self.count = 0;
        self.live = None;
    }

    pub fn set_emitting(&mut self, on: bool) {
        self.config.emitting = on;
    }

    /// Points kept (not counting the live position).
    pub fn kept(&self) -> usize {
        self.count
    }

    /// Age every point by `dt` seconds, drop the ones past their lifetime,
    /// then follow `position`: keep it when the trail is emitting and it is
    /// [`min_vertex_distance`](TrailConfig::min_vertex_distance) from the
    /// newest kept point (the first point is kept at once). A `dt` that is
    /// not positive ages nothing; a position that is not finite is ignored.
    pub fn update(&mut self, dt: f32, position: Vec3) {
        if N == 0 {
            return;
        }
        if dt > 0.0 && dt.is_finite() {
            for k in 0..self.count {
                let at = (self.first + k) % N;
                self.kept[at].age += dt;
            }
        }
        let life = self.config.lifetime;
        // Alive while younger than the lifetime (a NaN lifetime keeps nothing).
        let alive = |k: &Kept| k.age < life;
        while self.count > 0 && !alive(&self.kept[self.first]) {
            self.first = (self.first + 1) % N;
            self.count -= 1;
        }
        if !(position.x.is_finite() && position.y.is_finite() && position.z.is_finite()) {
            return;
        }
        self.live = Some(position);
        if !self.config.emitting {
            return;
        }
        let far_enough = match self.newest() {
            None => true,
            Some(last) => {
                let d = position - last;
                let min = self.config.min_vertex_distance;
                if min > 0.0 {
                    d.dot(d) >= min * min
                } else {
                    true
                }
            }
        };
        if far_enough {
            if self.count == N {
                self.first = (self.first + 1) % N;
                self.count -= 1;
            }
            let at = (self.first + self.count) % N;
            self.kept[at] = Kept { position, age: 0.0 };
            self.count += 1;
        }
    }

    fn newest(&self) -> Option<Vec3> {
        (self.count > 0).then(|| self.kept[(self.first + self.count - 1) % N].position)
    }

    /// Whether the live position is a point of the strand: while emitting,
    /// and not where the newest kept point already is.
    fn has_head(&self) -> bool {
        self.config.emitting
            && match (self.live, self.newest()) {
                (Some(l), Some(k)) => l != k,
                (Some(_), None) => false,
                _ => false,
            }
    }

    /// The `i`-th point from the newest: `(position, age)`.
    fn nth(&self, i: usize) -> (Vec3, f32) {
        let head = self.has_head();
        if head && i == 0 {
            return (self.live.unwrap_or(Vec3::ZERO), 0.0);
        }
        let back = if head { i - 1 } else { i };
        let k = self.kept[(self.first + self.count - 1 - back) % N];
        (k.position, k.age)
    }
}

impl<const N: usize> Strand for Trail<N> {
    fn len(&self) -> usize {
        self.count + usize::from(self.has_head())
    }

    fn point(&self, i: usize) -> Vec3 {
        self.nth(i).0
    }

    fn param(&self, i: usize) -> Option<f32> {
        match self.config.along {
            Along::Length => None,
            Along::Age => {
                let life = self.config.lifetime;
                Some(if life > 0.0 {
                    self.nth(i).1 / life
                } else {
                    1.0
                })
            }
        }
    }
}
