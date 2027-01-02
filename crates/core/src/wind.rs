//! Wind over the world (issue #374, ADR 0130): a direction, a strength and a
//! gust field that scrolls over the ground.
//!
//! [`WindFrame`] is the CPU reference of the sway: the PC's and the Web's
//! vertex stage computes the same numbers from the same values
//! (`shaders_tnl.wgsl`), and a game samples it for its flags and particles
//! ([`Wind::at`]) so they agree with the plants.
//!
//! The game sets the frame's wind with
//! [`Renderer::set_wind`](crate::Renderer::set_wind) and which draws move with
//! [`Renderer::set_sway`](crate::Renderer::set_sway); both are cleared at
//! `begin_frame`. Targets without the tier ([`crate::Caps::wind_sway`]) draw
//! plants still.
//!
//! A vertex moves with its height above the draw's root (the matrix's
//! translation): the plant leans along the wind (bend), and its upper parts
//! shake (flutter). The mask of the flutter is the height, until a model has
//! a vertex mask of its own.

use crate::math::{Vec2, Vec3};
use crate::math3d::{sqrt, to_i32};
use crate::water::{frac, sin_turns};

/// Above the root: the height a bend starts to grow linearly with, metres.
const BEND_HEIGHT: f32 = 0.5;
/// Flutter cycles per second.
const FLUTTER_HZ: f32 = 3.0;
/// The height the flutter reaches its full size, metres.
const FLUTTER_HEIGHT: f32 = 0.25;
/// Steps of a draw's response (4 bits in the GPU's instance).
pub const SWAY_STEPS: u8 = 15;

/// The wind of a frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Wind {
    /// Where it blows, on the XZ plane `(x, z)`; any length.
    pub direction: Vec2,
    /// How far a plant leans: metres at 1 m above the root are about
    /// `strength * 2 / 3`.
    pub strength: f32,
    /// How much it gusts, 0 (steady) to 1 (from calm to twice as strong).
    pub gust: f32,
    /// Distance between two gusts, metres.
    pub gust_size: f32,
    /// How fast the gusts travel along the wind, metres per second.
    pub gust_speed: f32,
    /// How far leaves shake, metres.
    pub flutter: f32,
}

impl Wind {
    pub const CALM: Wind = Wind {
        direction: Vec2 { x: 1.0, y: 0.0 },
        strength: 0.0,
        gust: 0.0,
        gust_size: 8.0,
        gust_speed: 0.0,
        flutter: 0.0,
    };

    /// A light breeze along +X.
    pub const BREEZE: Wind = Wind {
        direction: Vec2 { x: 1.0, y: 0.0 },
        strength: 0.25,
        gust: 0.6,
        gust_size: 6.0,
        gust_speed: 2.5,
        flutter: 0.015,
    };

    /// Most strength a scene's wind has.
    pub const MAX_STRENGTH: f32 = 4.0;

    /// The wind a scene's `environment.wind` says: where it blows, how hard
    /// and how much it gusts, each held to its range; the size of the gusts,
    /// their speed and the shake of the leaves are [`BREEZE`](Self::BREEZE)'s.
    pub fn of_scene(direction: [f32; 2], strength: f32, gust: f32) -> Wind {
        let held = |v: f32, most: f32| if v >= 0.0 { v.min(most) } else { 0.0 };
        Wind {
            direction: Vec2::new(direction[0], direction[1]),
            strength: held(strength, Self::MAX_STRENGTH),
            gust: held(gust, 1.0),
            ..Self::BREEZE
        }
    }

    /// What the wind is at `time` seconds, ready to sample.
    pub fn at_time(&self, time: f32) -> WindFrame {
        let (x, z) = (self.direction.x, self.direction.y);
        let len = sqrt(x * x + z * z);
        let dir = if len > 1e-6 {
            Vec2::new(x / len, z / len)
        } else {
            Vec2::ZERO
        };
        let per_cell = if self.gust_size > 0.01 {
            1.0 / self.gust_size
        } else {
            0.0
        };
        let travel = self.gust_speed * time * per_cell;
        WindFrame {
            dir,
            strength: self.strength.max(0.0),
            gust: self.gust.clamp(0.0, 1.0),
            per_cell,
            scroll: Vec2::new(dir.x * travel, dir.y * travel),
            flutter: self.flutter.max(0.0),
            phase: frac(time * FLUTTER_HZ),
        }
    }

    /// The push at world `(x, z)`: direction times strength times the gust
    /// there. What flags and particles follow.
    pub fn at(&self, x: f32, z: f32, time: f32) -> Vec2 {
        let f = self.at_time(time);
        let k = f.strength * f.gust_at(x, z);
        Vec2::new(f.dir.x * k, f.dir.y * k)
    }
}

/// A draw's response in the steps both paths use: `response` 0..=1 as 0 to
/// [`SWAY_STEPS`].
pub fn sway_steps(response: f32) -> u8 {
    to_i32(response.clamp(0.0, 1.0) * SWAY_STEPS as f32 + 0.5) as u8
}

/// A [`Wind`] at one time: the values the vertex stage gets.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct WindFrame {
    /// Unit, or zero.
    pub dir: Vec2,
    pub strength: f32,
    pub gust: f32,
    /// Gust cells per metre.
    pub per_cell: f32,
    /// How far the gusts have travelled, in cells.
    pub scroll: Vec2,
    pub flutter: f32,
    /// The flutter's clock, turns.
    pub phase: f32,
}

/// A value 0..1 per lattice point: an integer hash, the same on the GPU.
fn lattice(ix: i32, iz: i32) -> f32 {
    let mut h = (ix as u32).wrapping_mul(0x8DA6_B343) ^ (iz as u32).wrapping_mul(0xD816_3841);
    h = (h ^ (h >> 13)).wrapping_mul(0x5BD1_E995);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 65535.0
}

fn floor(x: f32) -> i32 {
    let i = to_i32(x);
    if i as f32 > x { i - 1 } else { i }
}

impl WindFrame {
    /// Two rows of four, as the vertex stage reads them: direction,
    /// strength, gust; scroll, cells per metre, flutter. The phase goes
    /// beside (the shader's `wind.z` of the third).
    pub fn rows(&self) -> [[f32; 4]; 3] {
        [
            [self.dir.x, self.dir.y, self.strength, self.gust],
            [self.scroll.x, self.scroll.y, self.per_cell, self.flutter],
            [self.phase, 0.0, 0.0, 0.0],
        ]
    }

    /// The gust at world `(x, z)`: a factor between `1 - gust` and
    /// `1 + gust`.
    pub fn gust_at(&self, x: f32, z: f32) -> f32 {
        let (x, z) = (
            x * self.per_cell - self.scroll.x,
            z * self.per_cell - self.scroll.y,
        );
        let (ix, iz) = (floor(x), floor(z));
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        let (fx, fz) = (smooth(x - ix as f32), smooth(z - iz as f32));
        let (a, b) = (lattice(ix, iz), lattice(ix.wrapping_add(1), iz));
        let (c, d) = (
            lattice(ix, iz.wrapping_add(1)),
            lattice(ix.wrapping_add(1), iz.wrapping_add(1)),
        );
        let near = a + (b - a) * fx;
        let far = c + (d - c) * fx;
        let n = near + (far - near) * fz;
        1.0 + self.gust * (2.0 * n - 1.0)
    }

    /// How far the vertex at world `p` of a plant rooted at `root` moves,
    /// for a draw of `response` steps ([`sway_steps`]).
    pub fn sway(&self, root: Vec3, p: Vec3, response: u8) -> Vec3 {
        self.sway_leaf(root, p, response, None)
    }

    /// [`Self::sway`] of a vertex whose model says how much its leaf
    /// flutters ([`crate::render3d::Mesh::flutter`], 0..=254). The lean stays
    /// the height's: a mask says what shakes, not what bends.
    pub fn sway_leaf(&self, root: Vec3, p: Vec3, response: u8, leaf: Option<u8>) -> Vec3 {
        let h = p.y - root.y;
        let h = if h > 0.0 { h } else { 0.0 };
        if response == 0 {
            return Vec3::ZERO;
        }
        let r = response.min(SWAY_STEPS) as f32 / SWAY_STEPS as f32;
        // The whole plant leans together: the gust of its root.
        let lean = self.strength * self.gust_at(root.x, root.z) * r * (h * h / (h + BEND_HEIGHT));
        let mask = match leaf {
            Some(f) => f32::from(f.min(254)) / 254.0,
            None => {
                let up = h / FLUTTER_HEIGHT;
                if up < 1.0 { up } else { 1.0 }
            }
        };
        let shake =
            self.flutter * mask * r * sin_turns(self.phase + p.x * 1.7 + p.y * 0.9 + p.z * 1.3);
        let (dx, dz) = (self.dir.x * lean, self.dir.y * lean);
        // Leaning, the stem keeps its length: the tip comes down.
        let drop = if h > 0.0 {
            let d = (dx * dx + dz * dz) / (2.0 * h);
            if d < h * 0.5 { d } else { h * 0.5 }
        } else {
            0.0
        };
        Vec3::new(
            dx - self.dir.y * shake,
            shake * 0.5 - drop,
            dz + self.dir.x * shake,
        )
    }

    /// The most a vertex up to `height` above its root moves: for culling.
    pub fn reach(&self, height: f32) -> f32 {
        let height = if height > 0.0 { height } else { 0.0 };
        1.5 * self.strength * (1.0 + self.gust) * height + 1.2 * self.flutter
    }
}
