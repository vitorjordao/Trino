//! The `light` component (issue #176, ADR 0088): a point or a spot light on
//! an entity, in files.

use serde::{Deserialize, Serialize};
use trino_core::scene_light::{LampShadow, LightSource, SceneLight};
use trino_core::{Color, LightKind, LightShadow, LocalLight, Vec3};

/// A light at the entity's position, which it follows; a spot shines along
/// the entity's +Z (`rot: (90, 0, 0)` points it down). `light: Some(())` is a
/// white point light that reaches 6 m. A platform's `max_local_lights` best
/// ones light a frame ([`trino_core::LightPicker`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct LightComponent {
    pub kind: LightKindDef,
    pub color: [u8; 3],
    /// Multiplies `color`.
    pub intensity: f32,
    /// Where it reaches zero, world units (the entity's scale does not
    /// change it).
    pub radius: f32,
    /// The shadow it casts where the platform can draw one
    /// (`Caps::max_shadowed_lights`), under `environment.linear_light`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<LampShadowDef>,
}

impl Default for LightComponent {
    fn default() -> Self {
        LightComponent {
            kind: LightKindDef::Point,
            color: [255, 255, 255],
            intensity: 1.0,
            radius: 6.0,
            shadow: None,
        }
    }
}

/// The shape of a [`LightComponent`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum LightKindDef {
    /// Every way.
    #[default]
    Point,
    /// A cone along +Z. Half-angles in degrees: full strength inside
    /// `inner`, nothing past `outer`.
    Spot { inner: f32, outer: f32 },
}

impl LightKindDef {
    /// The cone a new spot starts with.
    pub const SPOT: LightKindDef = LightKindDef::Spot {
        inner: 20.0,
        outer: 30.0,
    };
}

/// The shadow of a [`LightComponent`] ([`LightShadow`]).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct LampShadowDef {
    /// How much of the light it takes away, 0 to 1.
    pub strength: f32,
    /// World units, on top of the renderer's own.
    pub bias: f32,
    /// Width of the edge, 0 (hard) to 255.
    pub softness: u8,
    /// Nothing closer than this casts; 0 = a 64th of the radius.
    pub near: f32,
}

impl Default for LampShadowDef {
    fn default() -> Self {
        let of = LightShadow::of(&LocalLight::point(Vec3::ZERO, Color::WHITE, 1.0));
        LampShadowDef {
            strength: of.strength,
            bias: of.bias,
            softness: of.softness,
            near: of.near,
        }
    }
}

fn number(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { lo }
}

impl LightComponent {
    pub fn spot() -> LightComponent {
        LightComponent {
            kind: LightKindDef::SPOT,
            ..LightComponent::default()
        }
    }

    /// The light in the space of its entity, as the runtime keeps it.
    pub fn core(&self) -> SceneLight {
        let [r, g, b] = self.color;
        let shadow = self.shadow.map_or(LampShadow::NONE, |s| LampShadow {
            strength: number(s.strength, 0.0, 1.0),
            bias: number(s.bias, 0.0, f32::MAX),
            softness: s.softness,
            near: number(s.near, 0.0, f32::MAX),
        });
        SceneLight {
            node: 0,
            light: LocalLight {
                kind: match self.kind {
                    LightKindDef::Point => LightKind::Point,
                    LightKindDef::Spot { inner, outer } => {
                        let outer = number(outer, 0.0, 90.0);
                        LightKind::Spot {
                            dir: Vec3::new(0.0, 0.0, 1.0),
                            // (What a renderer does with one past `outer`.)
                            inner: number(inner, 0.0, outer).to_radians(),
                            outer: outer.to_radians(),
                        }
                    }
                },
                pos: Vec3::ZERO,
                color: Color::rgb(r, g, b),
                intensity: number(self.intensity, 0.0, f32::MAX),
                radius: number(self.radius, 0.0, f32::MAX),
            },
            shadow,
        }
    }

    /// What is wrong with its numbers, in words.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut want = |ok: bool, what: String| {
            if !ok {
                out.push(what);
            }
        };
        let (r, i) = (self.radius, self.intensity);
        want(
            r > 0.0 && r.is_finite(),
            format!("light radius {r}: it lights nothing"),
        );
        want(
            i > 0.0 && i.is_finite(),
            format!("light intensity {i}: it lights nothing"),
        );
        if let LightKindDef::Spot { inner, outer } = self.kind {
            want(
                (0.0..=outer).contains(&inner) && outer > 0.0 && outer <= 90.0,
                format!(
                    "spot half-angles {inner} and {outer}: they go 0 <= inner <= outer <= 90 degrees"
                ),
            );
        }
        if let Some(s) = self.shadow {
            want(
                (0.0..=1.0).contains(&s.strength),
                format!("light shadow strength {}: 0 to 1", s.strength),
            );
            want(
                s.bias >= 0.0 && s.near >= 0.0,
                "light shadow bias and near are not negative".into(),
            );
        }
        out
    }
}

impl crate::Resolved {
    /// The scene's lights where its entities are, for a
    /// [`trino_core::LightPicker`]; `visible` is
    /// [`visible_cells`](crate::Resolved::visible_cells)'s mask. The ids are
    /// indices into `items`.
    pub fn light_sources(&self, visible: u64) -> impl Iterator<Item = LightSource> + '_ {
        self.items.iter().enumerate().filter_map(move |(i, it)| {
            let l = it.light?;
            Some(LightSource {
                id: i as u32,
                light: l.at(&it.matrix),
                shadow: l.shadow,
                hidden: !trino_core::vis::in_view(it.cell, visible),
            })
        })
    }
}
