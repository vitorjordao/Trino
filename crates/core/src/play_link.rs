//! The link between a game and the tool that started it (ADR 0100): the scene
//! open in the editor and the point to start at, the files that change on disk
//! while the game runs, and the editor's Pause and Step.
//!
//! All of it is optional. [`Platform::play_link`](crate::Platform::play_link)
//! is `None` on the consoles, on the Web and in a shipped package, and a game
//! that never asks for it runs as if it did not exist. What the link carries
//! is plain data, so a game that reads its levels with its own code uses it
//! as well as one that draws the engine's baked scenes.
//!
//! ```ignore
//! fn update_with(&mut self, platform: &mut dyn Platform, input: &InputState,
//!                audio: &mut dyn Audio, dt: f32) {
//!     let mut dt = dt;
//!     if let Some(link) = platform.play_link() {
//!         if !self.asked {
//!             self.asked = true;
//!             if let Some(start) = link.start() {
//!                 self.open(start.scene, start.at);
//!             }
//!         }
//!         while let Some(file) = link.next_change() {
//!             self.reload |= file.starts_with("levels/");
//!         }
//!         match link.clock(dt) {
//!             Some(step) => dt = step,
//!             None => return, // paused: `render` draws the same frame again
//!         }
//!     }
//!     self.simulate(input, audio, dt);
//! }
//! ```
//!
//! The variables and files behind it, for a host of a game's own, are in
//! `docs/PLAY_FROM_EDITOR.md`.

use crate::Vec3;

/// What [`PlayLink::clock`] gives the update of one Step: a frame at 60 per
/// second, whatever the machine's rate is.
pub const STEP_SECONDS: f32 = 1.0 / 60.0;

/// Where to start: a point of the world and the way to face.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct StartPoint {
    pub pos: Vec3,
    /// Radians about Y, as an entity's rotation is: 0 faces +Z, a quarter
    /// turn faces +X.
    pub yaw: f32,
}

impl StartPoint {
    /// The way [`yaw`](Self::yaw) faces, level with the ground, of length 1.
    pub fn forward(&self) -> Vec3 {
        Vec3::new(
            crate::math3d::sin(self.yaw),
            0.0,
            crate::math3d::cos(self.yaw),
        )
    }
}

/// What the editor asks a game to open. Paths use `/` on every system.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct PlayStart<'a> {
    /// The scene's logical path (`scenes/harbor`): what
    /// [`BlobId::from_path`](crate::BlobId::from_path) takes. In a run the
    /// editor started its baked bytes are there even when the manifest does
    /// not list the scene.
    pub scene: &'a str,
    /// The scene's file, from the project's folder
    /// (`scenes/harbor.scene.ron`): for a game that reads its levels itself.
    pub file: &'a str,
    /// Where to put the player; `None`: where the scene starts by itself.
    pub at: Option<StartPoint>,
    /// The entity [`at`](Self::at) was taken from, by its names from the root
    /// (`town/gate/door`); `None` when the point is not an entity's.
    pub entity: Option<&'a str>,
}

/// What a development host offers a running game
/// ([`Platform::play_link`](crate::Platform::play_link)).
pub trait PlayLink {
    /// The scene and the point to start at; `None` when the run was not asked
    /// for any. It stays the same for the whole run: read it once.
    fn start(&self) -> Option<PlayStart<'_>>;

    /// The next file that changed on disk since the last call, from the
    /// project's folder (`scenes/harbor.scene.ron`,
    /// `assets/shared/levels/harbor.bin`), oldest first; `None` when there
    /// are no more. A file saved twice before the game asked comes once. By
    /// then the host has baked it and
    /// [`Platform::blob`](crate::Platform::blob) has the new bytes.
    fn next_change(&mut self) -> Option<&str>;

    /// The time this update should simulate, given the frame's `dt`: `dt`
    /// while the game runs, [`STEP_SECONDS`] for the one update of a Step,
    /// `None` while it is paused. Every call in one update answers the same.
    ///
    /// **Calling it is opting in**: the editor offers Pause and Step from the
    /// first call on, and leaves a game that never calls it alone.
    fn clock(&mut self, dt: f32) -> Option<f32>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math3d::Mat34;

    /// The yaw is an entity's: the engine's own rotation of +Z agrees.
    #[test]
    fn a_start_point_faces_as_an_entity_with_its_yaw() {
        for deg in [-170.0f32, -90.0, -35.0, 0.0, 20.0, 90.0, 180.0] {
            let p = StartPoint {
                pos: Vec3::new(4.0, 5.0, 6.0),
                yaw: deg.to_radians(),
            };
            let m = Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, p.yaw, 0.0),
                Vec3::ONE,
                Vec3::ZERO,
            );
            let (a, b) = (p.forward(), m.transform_point(Vec3::new(0.0, 0.0, 1.0)));
            let d = a - b;
            assert!(d.dot(d) < 1e-5, "{deg}: {a:?} {b:?}");
        }
        let quarter = StartPoint {
            yaw: core::f32::consts::FRAC_PI_2,
            ..StartPoint::default()
        };
        assert!(quarter.forward().x > 0.99);
    }
}
