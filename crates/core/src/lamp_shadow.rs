//! Shadows of local lights (issues #265 and #176, ADR 0084): a depth map
//! around a lamp the game marks, on the targets whose
//! [`crate::Caps::max_shadowed_lights`] is not 0 (the PC's native profile
//! and the Web, under the linear-light tier).
//!
//! A mark is a call of its own ([`crate::Renderer::set_light_shadows`]), not
//! a field of [`LocalLight`]: the consoles keep eight of those per light
//! list and have no use for it.
//!
//! [`LampMap`] is the CPU reference of the shaders (`lamp_visible` in
//! `linear.wgsl` and the light pass): which face of the map a point falls
//! on, where, and how much of the lamp reaches it.

use crate::light::{LightKind, LocalLight};
use crate::lit::bilinear_compare;
use crate::math::Vec3;
use crate::math3d::{Mat34, cos, sin, sqrt};

/// Most lights any target shadows at once.
pub const MAX_SHADOWED_LIGHTS: usize = 2;

/// The faces of a point light's map: +X, −X, +Y, −Y, +Z, −Z.
pub const MAX_FACES: usize = 6;

/// Texels of a face past its share of the directions, on each side: a point
/// moved off its surface and the widest filter around it
/// ([`LampMap::visibility`]) never leave the face the point is on.
pub const GUARD: f32 = 12.0;

/// Past this half-angle (60 degrees) a spot is mapped as a point light is,
/// with six faces: one would spend its texels on its rim.
const WIDEST_FACE: f32 = core::f32::consts::FRAC_PI_3;

/// A local light that casts shadows ([`crate::Renderer::set_light_shadows`]).
///
/// It names the light by where it is and how it shines, so it holds in every
/// list the light is part of, whatever its place there, and while its color
/// or intensity flickers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LightShadow {
    pub kind: LightKind,
    pub pos: Vec3,
    pub radius: f32,
    /// The share of this light its shadow takes, 0 to 1, in linear light.
    pub strength: f32,
    /// World units a caster must be in front of a surface by, on top of a
    /// texel of the map (which the engine adds): raise it where surfaces
    /// shadow themselves.
    pub bias: f32,
    /// 0 (hard) to 255 (softest), as [`crate::ShadowSettings::softness`].
    pub softness: u8,
    /// World units around the light where nothing casts: a bulb inside its
    /// own shade. 0 takes a 64th of the radius.
    pub near: f32,
}

impl LightShadow {
    /// `light`'s whole shadow, filtered as the sun's is by default.
    pub const fn of(light: &LocalLight) -> LightShadow {
        LightShadow {
            kind: light.kind,
            pos: light.pos,
            radius: light.radius,
            strength: 1.0,
            bias: 0.0,
            softness: 160,
            near: 0.0,
        }
    }

    pub const fn with_strength(self, strength: f32) -> LightShadow {
        LightShadow { strength, ..self }
    }

    pub const fn with_bias(self, bias: f32) -> LightShadow {
        LightShadow { bias, ..self }
    }

    pub const fn with_softness(self, softness: u8) -> LightShadow {
        LightShadow { softness, ..self }
    }

    pub const fn with_near(self, near: f32) -> LightShadow {
        LightShadow { near, ..self }
    }

    /// Whether this is the shadow of `light`.
    pub fn is_of(&self, light: &LocalLight) -> bool {
        self.pos == light.pos && self.radius == light.radius && self.kind == light.kind
    }

    /// Every number in its range, `near` settled; `None` when no shadow
    /// would show (a strength of 0, a light without a place or a reach).
    pub fn checked(&self) -> Option<LightShadow> {
        let p = self.pos;
        let placed = p.x.is_finite() && p.y.is_finite() && p.z.is_finite();
        let shines = match self.kind {
            LightKind::Point => true,
            LightKind::Spot { dir, outer, .. } => {
                let d = dir.dot(dir);
                d.is_finite() && d > 0.0 && outer.is_finite()
            }
        };
        // `!(x > 0)` also catches NaN.
        let some = self.strength > 0.0 && self.radius > 0.0 && self.radius.is_finite();
        if !(placed && shines && some) {
            return None;
        }
        let near = if self.near > 0.0 {
            self.near.min(self.radius * 0.5)
        } else {
            self.radius / 64.0
        };
        Some(LightShadow {
            strength: self.strength.min(1.0),
            bias: if self.bias > 0.0 && self.bias.is_finite() {
                self.bias
            } else {
                0.0
            },
            near,
            ..*self
        })
    }
}

/// One square view out of the lamp.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LampFace {
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
}

/// The map of one [`LightShadow`] and how a pixel reads it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LampMap {
    pub pos: Vec3,
    pub near: f32,
    pub far: f32,
    /// Texels per side of a face.
    pub size: u32,
    /// Half a face's width at a distance of 1, the guard texels included.
    pub tan: f32,
    pub faces: [LampFace; MAX_FACES],
    /// Faces in use: 1 (a spot) or 6.
    pub count: usize,
    pub strength: f32,
    pub bias: f32,
    /// Between two compares, texels, and compares per side.
    pub spacing: f32,
    pub taps: u32,
}

impl LampMap {
    /// The map of `shadow` ([`LightShadow::checked`]) with faces of `size`
    /// texels, filtered over `taps` compares a side.
    pub fn new(shadow: &LightShadow, size: u32, taps: u32) -> LampMap {
        let size = size.max(64);
        let guard = 1.0 / (1.0 - 2.0 * GUARD / size as f32);
        let axis = |x, y, z| Vec3::new(x, y, z);
        let face = |forward: Vec3| {
            let side = if forward.y.abs() < 0.9 {
                axis(0.0, 1.0, 0.0)
            } else {
                axis(1.0, 0.0, 0.0)
            };
            let right = side.cross(forward).normalized();
            LampFace {
                right,
                up: forward.cross(right),
                forward,
            }
        };
        let mut faces = [
            axis(1.0, 0.0, 0.0),
            axis(-1.0, 0.0, 0.0),
            axis(0.0, 1.0, 0.0),
            axis(0.0, -1.0, 0.0),
            axis(0.0, 0.0, 1.0),
            axis(0.0, 0.0, -1.0),
        ]
        .map(face);
        let (mut tan, mut count) = (guard, MAX_FACES);
        if let LightKind::Spot { dir, outer, .. } = shadow.kind
            && outer <= WIDEST_FACE
        {
            let half = outer.max(1e-3);
            (tan, count) = (guard * sin(half) / cos(half), 1);
            faces[0] = face(dir.normalized());
        }
        LampMap {
            pos: shadow.pos,
            near: shadow.near,
            far: shadow.radius,
            size,
            tan,
            faces,
            count,
            strength: shadow.strength,
            bias: shadow.bias,
            spacing: 1.0 + shadow.softness as f32 / 255.0 * 1.5,
            taps,
        }
    }

    /// The face the direction `d` out of the lamp falls on.
    pub fn face(&self, d: Vec3) -> usize {
        if self.count == 1 {
            return 0;
        }
        let (x, y, z) = (d.x.abs(), d.y.abs(), d.z.abs());
        if x >= y && x >= z {
            (d.x < 0.0) as usize
        } else if y >= z {
            2 + (d.y < 0.0) as usize
        } else {
            4 + (d.z < 0.0) as usize
        }
    }

    /// The map's depth at `z` along a face's axis: 0 at `near`, 1 at `far`.
    pub fn depth(&self, z: f32) -> f32 {
        (1.0 - self.near / z) * (self.far / (self.far - self.near))
    }

    /// World to face `i`: `right` and `up` over the face's half width, and
    /// the distance along its axis (what a projection divides by).
    pub fn matrix(&self, i: usize) -> Mat34 {
        let f = &self.faces[i];
        let row = |v: Vec3| [v.x, v.y, v.z, -v.dot(self.pos)];
        let k = 1.0 / self.tan;
        Mat34 {
            m: [row(f.right * k), row(f.up * k), row(f.forward)],
        }
    }

    /// Whether something in the sphere `center`, `radius` may show on face
    /// `i`.
    pub fn sees(&self, i: usize, center: Vec3, radius: f32) -> bool {
        let f = &self.faces[i];
        let d = center - self.pos;
        let (x, y, z) = (d.dot(f.right).abs(), d.dot(f.up).abs(), d.dot(f.forward));
        // The far plane is square to the face's axis: its corners are
        // farther than `far`, and nothing out there is lit.
        let reach = self.far + radius;
        let slack = radius * sqrt(1.0 + self.tan * self.tan);
        d.dot(d) < reach * reach
            && z + radius > self.near
            && x - z * self.tan < slack
            && y - z * self.tan < slack
    }

    /// How much of the lamp reaches the point `pos` of unit normal `n`,
    /// 0..1. `depth(face, x, y)` is a texel of the map (1 where nothing
    /// casts), rows from the top.
    ///
    /// The point is read a little off its surface, by what clears a flat
    /// surface of every texel the filter reads: the filter's reach times the
    /// sine between the surface's normal and the face's axis.
    pub fn visibility(&self, pos: Vec3, n: Vec3, depth: &dyn Fn(usize, i32, i32) -> f32) -> f32 {
        let d = pos - self.pos;
        // Past its reach the lamp gives nothing to take.
        if d.dot(d) >= self.far * self.far || n.dot(d) >= 0.0 {
            return 1.0;
        }
        let i = self.face(d);
        let f = &self.faces[i];
        let z = d.dot(f.forward);
        if z <= self.near {
            return 1.0;
        }
        let size = self.size as f32;
        let texel = 2.0 * self.tan * z / size;
        let half = (self.taps as f32 - 1.0) * 0.5;
        let facing = n.dot(f.forward);
        let slope = sqrt((1.0 - facing * facing).max(0.0));
        let d = d + n * (texel * (half * self.spacing + 1.0) * 1.42 * slope);
        let z = d.dot(f.forward).max(self.near);
        let reference = self.depth((z - texel - self.bias).max(self.near));
        let k = 0.5 / (z * self.tan);
        let x = (0.5 + d.dot(f.right) * k) * size;
        let y = (0.5 - d.dot(f.up) * k) * size;
        // Off a spot's only face: out of its cone.
        let edge = 0.5 * size;
        if (x - edge).abs() >= edge || (y - edge).abs() >= edge {
            return 1.0;
        }
        let mut lit = 0.0;
        for b in 0..self.taps {
            for a in 0..self.taps {
                lit += bilinear_compare(
                    x + (a as f32 - half) * self.spacing,
                    y + (b as f32 - half) * self.spacing,
                    self.size,
                    reference,
                    &|x, y| depth(i, x, y),
                );
            }
        }
        1.0 - self.strength * (1.0 - lit / (self.taps * self.taps) as f32)
    }
}
