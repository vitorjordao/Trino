//! The `particles` and `camera` components (issue #339, ADR 0107), in files.

use serde::{Deserialize, Serialize};
use trino_core::{BlobId, Camera3, SceneCamera, SceneEffect, Vec3};

/// A particle effect at the entity's position, which it follows:
/// `particles: Some((effect: "particles/embers"))`. The effect's direction
/// turns with the entity; its scale changes nothing.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParticlesComponent {
    /// The effect's logical path (`particles/<name>`).
    pub effect: String,
    /// Whether it plays from the start; one that doesn't waits for the game.
    #[serde(default = "crate::yes", skip_serializing_if = "crate::is_true")]
    pub playing: bool,
}

impl ParticlesComponent {
    pub fn new(effect: impl Into<String>) -> Self {
        ParticlesComponent {
            effect: effect.into(),
            playing: true,
        }
    }

    /// The record of node `node`.
    pub fn core(&self, node: u32) -> SceneEffect {
        SceneEffect {
            node,
            effect: BlobId::from_path(&self.effect),
            playing: self.playing,
        }
    }

    /// What is wrong with it, in words.
    pub fn problems(&self) -> Vec<String> {
        let ok = self.effect.starts_with("particles/");
        let said = || {
            format!(
                "`{}` is not a particle effect (`particles/<name>`)",
                self.effect
            )
        };
        (!ok).then(said).into_iter().collect()
    }
}

/// A camera at the entity's position, looking along its +Z with its +Y up:
/// another view of the scene beside `environment.camera`. `camera: Some(())`
/// has the engine's own field of view and near plane.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct CameraComponent {
    /// Vertical field of view, degrees.
    pub fov: f32,
    /// Nothing nearer is drawn, world units
    /// ([`Camera3::NEAR_MIN`]..=[`Camera3::NEAR_MAX`]).
    pub near: f32,
    /// How far it shows things, world units; missing for no end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub far: Option<f32>,
}

impl Default for CameraComponent {
    fn default() -> Self {
        CameraComponent {
            fov: 60.0,
            near: Camera3::DEFAULT.near,
            far: None,
        }
    }
}

impl CameraComponent {
    /// The field of view a camera keeps, degrees.
    pub const FOV: std::ops::RangeInclusive<f32> = 1.0..=170.0;

    /// The record of node `node`: every number in the range the runtime holds
    /// it to ([`Self::problems`] says which was not).
    pub fn core(&self, node: u32) -> SceneCamera {
        let within = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        SceneCamera {
            node,
            fov_y: within(self.fov, *Self::FOV.start(), *Self::FOV.end()).to_radians(),
            near: within(self.near, Camera3::NEAR_MIN, Camera3::NEAR_MAX),
            far: self.far.map_or(0.0, |f| within(f, 0.0, f32::MAX)),
        }
    }

    /// What is wrong with its numbers, in words.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let (min, max) = (Camera3::NEAR_MIN, Camera3::NEAR_MAX);
        if !Self::FOV.contains(&self.fov) {
            out.push(format!(
                "camera field of view {}: 1 to 170 degrees",
                self.fov
            ));
        }
        if !(min..=max).contains(&self.near) {
            out.push(format!("camera near {}: {min} to {max}", self.near));
        }
        if let Some(f) = self.far
            && !(f.is_finite() && f > self.near)
        {
            out.push(format!("camera far {f}: it shows nothing"));
        }
        out
    }
}

impl crate::Resolved {
    /// The scene's cameras (`camera`), in the order of the file, beside the
    /// environment's: their items, each with its record.
    pub fn cameras(&self) -> impl Iterator<Item = (&crate::DrawItem, SceneCamera)> {
        self.items.iter().filter_map(|i| Some((i, i.camera?)))
    }

    /// The camera of the entity named `name`: its name path, or the end of it.
    pub fn camera(&self, name: &str) -> Option<(&crate::DrawItem, SceneCamera)> {
        let whole = self.cameras().find(|(i, _)| i.name == name);
        whole.or_else(|| {
            let end = format!("/{name}");
            self.cameras().find(|(i, _)| i.name.ends_with(&end))
        })
    }
}

impl crate::DrawItem {
    /// Whether `view`, the camera of the item `from`, shows this one: not when
    /// its model lies wholly past `far` ([`SceneCamera::reaches`]).
    pub fn shown_by(
        &self,
        from: &Self,
        view: &SceneCamera,
        bounds: &std::collections::BTreeMap<String, crate::ModelBounds>,
    ) -> bool {
        let model = self.model.as_ref().and_then(|(_, path)| bounds.get(path));
        // (Its box in the world: a floor's tile is often a cube made flat.)
        let (at, radius) = match model {
            None => (self.matrix.transform_point(Vec3::ZERO), 0.0),
            Some((min, max)) => {
                let b = trino_core::Aabb {
                    min: crate::v3(*min),
                    max: crate::v3(*max),
                }
                .transformed(&self.matrix);
                let half = (b.max - b.min) * 0.5;
                (b.min + half, half.dot(half).sqrt())
            }
        };
        view.reaches(&from.matrix, at, radius)
    }
}

/// Does the entity, or one under it or that its instance adds, carry an effect
/// or a camera?
pub(crate) fn uses(e: &crate::Entity) -> bool {
    let overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    let mut added = overrides.flat_map(|o| &o.added);
    e.particles.is_some() || e.camera.is_some() || added.any(uses) || e.children.iter().any(uses)
}
