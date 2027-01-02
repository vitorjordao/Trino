//! The scale the walk is drawn at: 1, but on the N64.
//!
//! The N64's RSP takes a textured mesh only where no edge spans more than 3
//! units of view depth (`RspReject::Textured`: past that the CPU path splits),
//! and the 3 is absolute. Drawn at a quarter they are 12 m, so the street's
//! walls and houses go to the RSP (`docs/OLD_STREET.md`).
//!
//! The trap: every length that reaches the renderer is scaled, through
//! [`Scale`], or it lands four times off: the camera, the matrices, the fog,
//! the shadows and their receivers, the lamps. A glow or a particle would need
//! it too; the console's street has none. The near plane is not scaled: the
//! overlay has its own built in, and any other sends every draw to the CPU
//! (`RspReject::CustomNear`), so at a quarter it cuts at 0.2 m of street.
//! The game itself stays in metres: the simulation, the cells, portals and the
//! door, and the distances of the levels of detail.

use trino_core::shadow::{MAX_SHADOW_PLANES, ShadowPlane};
use trino_core::{Camera3, Fog, Mat34, Renderer, ShadowCast, ShadowSettings, Vec3};

/// How much smaller than the street the console's picture is drawn.
pub const DRAW_SCALE: f32 = if cfg!(target_os = "none") { 0.25 } else { 1.0 };

/// Lengths on their way to the renderer. At 1 each passes through bit for bit.
#[derive(Clone, Copy)]
pub(crate) struct Scale(pub f32);

impl Scale {
    pub fn length(self, x: f32) -> f32 {
        x * self.0
    }

    /// The matrix the street's nodes hang from.
    pub fn root(self) -> Mat34 {
        if self.0 == 1.0 {
            return Mat34::IDENTITY;
        }
        let k = Vec3::new(self.0, self.0, self.0);
        Mat34::from_rotation_scale_translation(Vec3::ZERO, k, Vec3::ZERO)
    }

    pub fn matrix(self, m: Mat34) -> Mat34 {
        if self.0 == 1.0 {
            m
        } else {
            self.root().mul(&m)
        }
    }

    pub fn camera(self, c: Camera3) -> Camera3 {
        Camera3 {
            eye: c.eye * self.0,
            target: c.target * self.0,
            ..c
        }
    }

    pub fn fog(self, f: Fog) -> Fog {
        Fog {
            near: self.length(f.near),
            far: self.length(f.far),
            ..f
        }
    }

    pub fn cast(self, c: ShadowCast) -> ShadowCast {
        match c {
            ShadowCast::Blob { radius } => ShadowCast::Blob {
                radius: self.length(radius),
            },
            ShadowCast::Auto { blob_radius } => ShadowCast::Auto {
                blob_radius: self.length(blob_radius),
            },
            c => c,
        }
    }

    pub fn shadows(self, s: ShadowSettings) -> ShadowSettings {
        ShadowSettings {
            distance: self.length(s.distance),
            fade_distance: self.length(s.fade_distance),
            normal_bias: self.length(s.normal_bias),
            ..s
        }
    }

    pub fn set_receivers(self, r: &mut dyn Renderer, planes: &[ShadowPlane]) {
        if self.0 == 1.0 || planes.is_empty() {
            r.set_shadow_receivers(planes);
            return;
        }
        let mut scaled = [ShadowPlane::ground(0.0); MAX_SHADOW_PLANES];
        let n = planes.len().min(MAX_SHADOW_PLANES);
        for (out, p) in scaled.iter_mut().zip(planes) {
            *out = self.receiver(p);
        }
        r.set_shadow_receivers(&scaled[..n]);
    }

    fn receiver(self, p: &ShadowPlane) -> ShadowPlane {
        ShadowPlane {
            point: p.point * self.0,
            half: p.half * self.0,
            ..*p
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Vec2;

    /// The walk has no receiver today: `tests/scale.rs` sees none.
    #[test]
    fn a_receiver_keeps_its_place_in_the_picture() {
        let p = ShadowPlane {
            point: Vec3::new(4.0, -0.8, 12.0),
            half: Vec2::new(2.0, 6.0),
            ..ShadowPlane::ground(0.0)
        };
        let q = Scale(0.25).receiver(&p);
        assert_eq!(q.point, Vec3::new(1.0, -0.2, 3.0));
        assert_eq!(q.half, Vec2::new(0.5, 1.5));
        assert_eq!(Scale(1.0).receiver(&p), p);
    }
}
