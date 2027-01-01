//! Per-pixel lighting in linear light (issue #185, ADR 0067): the CPU
//! reference of the tier the PC's native profile and the Web draw while a
//! frame asks for it ([`crate::Renderer::set_linear_light`],
//! [`crate::Caps::linear_light`]). Off by default: without it every target
//! draws what it always drew.
//!
//! The engine's base light ([`crate::render3d::Light`]) sums the sun and
//! the ambient per vertex, on colors encoded for the screen, and stops at
//! the surface's own color. Here every term is a linear-light factor that
//! may pass 1, evaluated per pixel:
//!
//! ```text
//! out = albedo · diffuse · (ambient(n) + sun · max(n·l, 0) · visible + Σ local)
//!       + mirrored surroundings + highlights + emissive · texture
//! ```
//!
//! then fogged in linear light and encoded once. `visible` is the shadow
//! map's answer and touches the sun's terms alone ([`ShadowLookup`]). The
//! factors are plain multipliers of the albedo: no π appears, a white
//! surface facing a sun of 1 is white.
//!
//! [`shade_linear`], [`fog_linear`] and [`ShadowLookup::visibility`] are
//! what the shaders (`linear.wgsl`) are held to.

use crate::light::{LightKind, LocalLight, spot_cone};
use crate::math::{Color, Vec3};
use crate::math3d::{Mat34, sqrt};
use crate::post::{decode, encode, pow};
pub use crate::reflection::Reflection;
use crate::reflection::head_on;
use crate::render3d::{Fog, Light};
pub use crate::sky_table::{SkyId, SkyTable};
use crate::surface::EmissiveStrength;

/// Which of a frame's translucent draws blend in linear light
/// ([`crate::Renderer::set_linear_blend`], issue #238, ADR 0068), where
/// [`crate::Caps::linear_blend`] is true (the PC's native profile and the
/// Web). All off by default: every draw then mixes the encoded values, as
/// it always did.
///
/// The colors a game gives stay display colors; what changes is the sum.
/// A white at half alpha over black shows 188, half the light, and not
/// 128. [`over`], [`add`] and [`over_premultiplied`] are the reference.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct LinearBlend {
    /// The 3D's: translucent and additive models, billboards, particles,
    /// ribbons and water. Opaque draws and the engine's own effects
    /// (shadows, occlusion, atmosphere, post) look the same either way.
    ///
    /// **With a post stack** ([`crate::Renderer::set_post`]) it puts the
    /// whole picture of the 3D in linear light, at no copy: antialiased
    /// edges then average light too, and 2D or text drawn before the
    /// frame's last 3D draw is part of that picture whatever `ui` and
    /// `text` say. **The last 3D draw is the last one in view**: one that
    /// is culled doesn't count, so a panel drawn before it can change
    /// between frames. For a steady HUD, draw it after all the 3D, or turn
    /// the three on together.
    ///
    /// Asking for it anywhere on the screen, even around draws that turn
    /// out to be out of view, is asking for the whole frame.
    pub scene: bool,
    /// The 2D layer: sprites, rectangles and free-form triangles.
    pub ui: bool,
    /// Text: its translucency and the antialiased edges of its glyphs.
    pub text: bool,
}

impl LinearBlend {
    /// Nothing: the frame as always.
    pub const OFF: LinearBlend = LinearBlend {
        scene: false,
        ui: false,
        text: false,
    };
    /// Every translucent draw.
    pub const ALL: LinearBlend = LinearBlend {
        scene: true,
        ui: true,
        text: true,
    };

    /// Does any draw blend in linear light?
    pub fn is_on(self) -> bool {
        self.scene || self.ui || self.text
    }
}

/// How local lights fade with distance under a [`LinearLight`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum LocalFalloff {
    /// The engine's curve ([`LocalLight::falloff`]): `(1 − d²/r²)²`, full
    /// strength at the light; the cone fades by a smoothstep.
    #[default]
    Smooth,
    /// Physical: `1/d²` windowed by `(1 − (d/r)⁴)²`, so it reaches exactly
    /// zero at the radius (Karis 2013, "Real Shading in Unreal Engine 4";
    /// Lagarde and de Rousiers 2014, "Moving Frostbite to PBR"). The
    /// light's `intensity` is what it gives one world unit away; closer
    /// than [`MIN_DISTANCE`] it stops growing. The cone fades by the square
    /// of the cosine's share between the two angles (the same course
    /// notes).
    InverseSquare,
}

/// How a spot fades between its two angles under a [`LinearLight`], by `t`:
/// how far the cosine is from the outer angle's (0) to the inner one's (1).
/// The base light's spots keep their smoothstep.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ConeFade {
    /// The falloff's own: [`Smooth`](Self::Smooth) with
    /// [`LocalFalloff::Smooth`], [`Squared`](Self::Squared) with
    /// [`LocalFalloff::InverseSquare`].
    #[default]
    Falloff,
    /// An S, `t²·(3 − 2t)`: half the light halfway, flat at both ends.
    Smooth,
    /// The linear ramp squared, `t²`: a quarter of the light halfway, with a
    /// crease at the inner angle.
    Squared,
}

impl ConeFade {
    /// [`Smooth`](Self::Smooth) or [`Squared`](Self::Squared): what lamps
    /// that fade by `falloff` draw.
    pub fn resolve(self, falloff: LocalFalloff) -> ConeFade {
        match (self, falloff) {
            (ConeFade::Falloff, LocalFalloff::Smooth) => ConeFade::Smooth,
            (ConeFade::Falloff, LocalFalloff::InverseSquare) => ConeFade::Squared,
            _ => self,
        }
    }

    /// The cone factor at `t`, under lamps that fade by `falloff`.
    pub fn at(self, t: f32, falloff: LocalFalloff) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self.resolve(falloff) {
            ConeFade::Squared => t * t,
            _ => t * t * (3.0 - 2.0 * t),
        }
    }
}

/// The nearest distance [`LocalFalloff::InverseSquare`] grows to, world
/// units.
pub const MIN_DISTANCE: f32 = 0.01;

impl LocalFalloff {
    /// The distance factor at squared distance `d2` for a light reaching
    /// `radius`.
    pub fn distance(self, d2: f32, radius: f32) -> f32 {
        let r2 = radius * radius;
        if r2 <= 0.0 || d2 >= r2 {
            return 0.0;
        }
        let s = d2 / r2;
        match self {
            LocalFalloff::Smooth => {
                let k = 1.0 - s;
                k * k
            }
            LocalFalloff::InverseSquare => {
                let w = 1.0 - s * s;
                w * w / d2.max(MIN_DISTANCE * MIN_DISTANCE)
            }
        }
    }
}

/// An ambient light as second-order spherical harmonics, already
/// convolved with the cosine lobe: what a white surface of normal `n`
/// receives, as a polynomial of `n`. The nine coefficients multiply, in
/// order,
///
/// ```text
/// 1,  x,  y,  z,  xy,  yz,  zx,  (3y² − 1)/2,  (x² − z²)/2
/// ```
///
/// with every normalization constant folded in. Build it from the light
/// around ([`from_radiance`](Self::from_radiance), or sample by sample with
/// [`add`](Self::add)), from three colors
/// ([`from_trilight`](Self::from_trilight)), or hand over coefficients of
/// your own ([`zonal`](Self::zonal), [`c`](Self::c)).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AmbientSh {
    pub c: [Vec3; 9],
}

impl AmbientSh {
    pub const BLACK: AmbientSh = AmbientSh { c: [Vec3::ZERO; 9] };

    /// The polynomials the coefficients multiply, at the unit normal `n`.
    pub fn basis(n: Vec3) -> [f32; 9] {
        [
            1.0,
            n.x,
            n.y,
            n.z,
            n.x * n.y,
            n.y * n.z,
            n.z * n.x,
            (3.0 * n.y * n.y - 1.0) * 0.5,
            (n.x * n.x - n.z * n.z) * 0.5,
        ]
    }

    /// The light a white surface of normal `n` receives (never negative:
    /// a second-order fit may dip under 0 opposite a strong light).
    pub fn eval(&self, n: Vec3) -> Vec3 {
        let b = AmbientSh::basis(n);
        let mut sum = Vec3::ZERO;
        for (c, k) in self.c.iter().zip(b) {
            sum += *c * k;
        }
        max0(sum)
    }

    /// An ambient that depends on the normal's height alone:
    /// `mean + linear·y + quadratic·(3y² − 1)/2`.
    pub const fn zonal(mean: Vec3, linear: Vec3, quadratic: Vec3) -> AmbientSh {
        let mut c = [Vec3::ZERO; 9];
        c[0] = mean;
        c[2] = linear;
        c[7] = quadratic;
        AmbientSh { c }
    }

    /// Adds light of `radiance` arriving from the unit direction `dir` over
    /// `share` of the whole sphere (its solid angle over 4π).
    ///
    /// Degree by degree the cosine lobe keeps π, 2π/3 and π/4 of the
    /// light's harmonics (Ramamoorthi and Hanrahan 2001). With the `2l + 1`
    /// of the addition theorem and the division by π of a white diffuse
    /// surface, a direction adds `1 + 2·(n·d) + 5/4·P₂(n·d)` times its
    /// share.
    pub fn add(&mut self, dir: Vec3, radiance: Vec3, share: f32) {
        let l = radiance * share;
        // P₂(n·d) = (3(n·d)² − 1)/2 over the basis above: the cross terms
        // give 3·dx·dy·xy…, the squares split into y² and x² − z².
        let q = 1.25;
        let k = [
            1.0,
            2.0 * dir.x,
            2.0 * dir.y,
            2.0 * dir.z,
            q * 3.0 * dir.x * dir.y,
            q * 3.0 * dir.y * dir.z,
            q * 3.0 * dir.z * dir.x,
            q * (3.0 * dir.y * dir.y - 1.0) * 0.5,
            q * 1.5 * (dir.x * dir.x - dir.z * dir.z),
        ];
        for (c, k) in self.c.iter_mut().zip(k) {
            *c += l * k;
        }
    }

    /// The ambient under the light `radiance(direction)`, from `rings` ×
    /// `2·rings` samples of equal solid angle.
    pub fn from_radiance(rings: u32, radiance: &dyn Fn(Vec3) -> Vec3) -> AmbientSh {
        let rings = rings.max(1);
        let turns = 2 * rings;
        let share = 1.0 / (rings * turns) as f32;
        let mut out = AmbientSh::BLACK;
        for i in 0..rings {
            // Equal steps of height cut a sphere into equal areas.
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / rings as f32;
            let r = sqrt((1.0 - y * y).max(0.0));
            for j in 0..turns {
                let a = core::f32::consts::TAU * (j as f32 + 0.5) / turns as f32;
                let d = Vec3::new(r * crate::math3d::cos(a), y, r * crate::math3d::sin(a));
                out.add(d, radiance(d), share);
            }
        }
        out
    }

    /// The ambient under a sky that goes from `equator` at the horizon to
    /// `sky` straight up and to `ground` straight down, linearly in the
    /// direction's height: the exact projection of that light. A smoother
    /// and paler result than [`Ambient::Trilight`], which reads the three
    /// colors by the normal's height.
    pub fn from_trilight(sky: Vec3, equator: Vec3, ground: Vec3) -> AmbientSh {
        // max(y, 0) over the Legendre polynomials is 1/4, 1/2, 5/16 in
        // degrees 0, 1, 2 (max(−y, 0): the odd one negated; the equator's
        // 1 − |y| what they leave of 1). The cosine lobe keeps 1, 2/3 and
        // 1/4 of each.
        AmbientSh::zonal(
            (sky + ground) * 0.25 + equator * 0.5,
            (sky - ground) * (1.0 / 3.0),
            (sky + ground - equator * 2.0) * (5.0 / 64.0),
        )
    }
}

/// The ambient of a [`LinearLight`], in linear light.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ambient {
    /// The same everywhere.
    Flat(Vec3),
    /// Three colors by the normal's height: `sky` up, `equator` at the
    /// horizon, `ground` down, mixed linearly between them.
    Trilight {
        sky: Vec3,
        equator: Vec3,
        ground: Vec3,
    },
    /// Second-order spherical harmonics.
    Sh(AmbientSh),
}

impl Ambient {
    /// What a white surface of unit normal `n` receives.
    pub fn eval(&self, n: Vec3) -> Vec3 {
        let (sh, up, down) = self.terms();
        max0(sh.eval(n) + up * n.y.max(0.0) + down * (-n.y).max(0.0))
    }

    /// The average over every direction: what a surface without a normal
    /// (a mesh vertex whose normal is zero) receives.
    pub fn mean(&self) -> Vec3 {
        // The harmonics past the first average to zero, `max(±y, 0)` to 1/4.
        let (sh, up, down) = self.terms();
        max0(sh.c[0] + (up + down) * 0.25)
    }

    /// Every kind in one form, the shader's: harmonics, plus a color times
    /// `max(y, 0)` and one times `max(−y, 0)`.
    pub fn terms(&self) -> (AmbientSh, Vec3, Vec3) {
        let flat = |c| AmbientSh::zonal(c, Vec3::ZERO, Vec3::ZERO);
        match *self {
            Ambient::Flat(c) => (flat(c), Vec3::ZERO, Vec3::ZERO),
            Ambient::Trilight {
                sky,
                equator,
                ground,
            } => (flat(equator), sky - equator, ground - equator),
            Ambient::Sh(sh) => (sh, Vec3::ZERO, Vec3::ZERO),
        }
    }
}

/// The frame's light in linear light
/// ([`crate::Renderer::set_linear_light`]). The direction and the fog stay
/// [`Light`]'s, the lamps [`crate::Renderer::set_local_lights`]'; `Light`'s
/// own colors, ambient and rim are not read.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LinearLight {
    /// The sun's color × intensity, linear: what a white surface facing it
    /// receives. May pass 1.
    pub sun: Vec3,
    pub ambient: Ambient,
    /// How the local lights fade.
    pub falloff: LocalFalloff,
    /// How the spots among them fade toward their outer angle.
    pub cone: ConeFade,
    /// The share of the light a surface scatters: multiplies the ambient's,
    /// the sun's and the lamps' diffuse (not the highlights nor the
    /// emissive). 1 = all of it; 0.96 is a dielectric that mirrors 4 %.
    pub diffuse: f32,
    /// How much of the sun a mapped shadow removes, 0 (none) to 1 (all).
    pub shadow_strength: f32,
    /// What the surfaces mirror of their surroundings. Off by default.
    pub reflection: Reflection,
    /// A sky for them to mirror in the place of the reflection's three
    /// colors ([`crate::Renderer::push_sky`], issue #299, ADR 0089), by its
    /// strength: with the reflection off nothing is mirrored. The colors
    /// stay what is drawn when it names no table of the frame.
    pub sky_table: SkyId,
    /// How far a metal's highlights go from the engine's own lobe (0, the
    /// default) to the metal's (1): the GGX one of the glTF specification,
    /// as bright as the color it mirrors head-on ([`metal_highlight`]). A
    /// partial metal takes its share of each; a surface of `metal` 0 never
    /// changes (issue #247, ADR 0083).
    pub metal_shine: f32,
}

impl LinearLight {
    /// A white sun of 1, no ambient.
    pub const DEFAULT: LinearLight = LinearLight {
        sun: Vec3::ONE,
        ambient: Ambient::Flat(Vec3::ZERO),
        falloff: LocalFalloff::Smooth,
        cone: ConeFade::Falloff,
        diffuse: 1.0,
        shadow_strength: 1.0,
        reflection: Reflection::OFF,
        sky_table: SkyId::NONE,
        metal_shine: 0.0,
    };

    /// `light`'s own colors decoded to linear light: the ambient color
    /// times its share, the sun times the rest, the ground color downward.
    /// A start for a scene lit for the base tier.
    pub fn from_light(light: &Light) -> LinearLight {
        let sky = linear(light.ambient_color) * light.ambient;
        LinearLight {
            sun: linear(light.color) * (1.0 - light.ambient),
            ambient: match light.ground {
                None => Ambient::Flat(sky),
                Some(g) => {
                    let ground = linear(g) * light.ambient;
                    Ambient::Trilight {
                        sky,
                        equator: (sky + ground) * 0.5,
                        ground,
                    }
                }
            },
            ..LinearLight::DEFAULT
        }
    }
}

impl LinearLight {
    /// This light with every number that is not finite as 0: one `NaN`
    /// would spread to every pixel. What a renderer keeps.
    pub fn finite(&self) -> LinearLight {
        let f = |v: f32| if v.is_finite() { v } else { 0.0 };
        let v3 = |v: Vec3| Vec3::new(f(v.x), f(v.y), f(v.z));
        let reflection = self.reflection.finite();
        LinearLight {
            sun: v3(self.sun),
            ambient: match self.ambient {
                Ambient::Flat(c) => Ambient::Flat(v3(c)),
                Ambient::Trilight {
                    sky,
                    equator,
                    ground,
                } => Ambient::Trilight {
                    sky: v3(sky),
                    equator: v3(equator),
                    ground: v3(ground),
                },
                Ambient::Sh(sh) => Ambient::Sh(AmbientSh { c: sh.c.map(v3) }),
            },
            falloff: self.falloff,
            cone: self.cone,
            diffuse: f(self.diffuse),
            shadow_strength: f(self.shadow_strength),
            sky_table: if reflection.is_on() {
                self.sky_table
            } else {
                SkyId::NONE
            },
            reflection,
            metal_shine: f(self.metal_shine).clamp(0.0, 1.0),
        }
    }
}

/// The intensity a lamp shines with here: never negative (a lamp takes no
/// light away), and 0 when it is not a finite number.
pub fn lamp_intensity(light: &LocalLight) -> f32 {
    if light.intensity.is_finite() {
        light.intensity.max(0.0)
    } else {
        0.0
    }
}

impl Default for LinearLight {
    fn default() -> Self {
        LinearLight::DEFAULT
    }
}

/// A point of a surface, in linear light.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LinearSurface {
    /// World position.
    pub pos: Vec3,
    /// Unit world normal; zero (a mesh without one) takes
    /// [`Ambient::mean`] alone.
    pub normal: Vec3,
    /// The color light multiplies: vertex color, tint and texture, each
    /// decoded, then multiplied.
    pub albedo: Vec3,
    /// Added after the light: the draw's [`emission`] times the decoded
    /// texture (a window's glow keeps its picture). It may pass 1.
    pub emissive: Vec3,
    /// 0..1 ([`crate::ModelParams::gloss`] / 255).
    pub gloss: f32,
    /// 0..1 ([`crate::ModelParams::metal`] / 255): the lights' diffuse given
    /// up, the ambient's kept (less what a [`Reflection`] replaces), and the
    /// highlights' color ([`crate::surface`]).
    pub metal: f32,
}

/// What lights a [`LinearSurface`].
#[derive(Clone, Copy, Debug)]
pub struct LinearScene<'a> {
    pub linear: &'a LinearLight,
    /// The direction the sun travels.
    pub sun_dir: Vec3,
    pub locals: &'a [LocalLight],
    /// [`crate::Renderer::set_wetness`].
    pub wetness: f32,
    /// The camera.
    pub eye: Vec3,
}

/// The light leaving `s` toward the eye, linear and unbounded; `visible`:
/// how much of the sun reaches it (1 without shadows).
pub fn shade_linear(s: &LinearSurface, scene: &LinearScene, visible: f32) -> Vec3 {
    shade_linear_lamps(s, scene, visible, &|_| 1.0)
}

/// [`shade_linear`] with the shadows of the local lights: `lamp_visible(i)`
/// is how much of `scene.locals[i]` reaches the point
/// ([`crate::lamp_shadow::LampMap::visibility`]).
pub fn shade_linear_lamps(
    s: &LinearSurface,
    scene: &LinearScene,
    visible: f32,
    lamp_visible: &dyn Fn(usize) -> f32,
) -> Vec3 {
    shade_linear_sky(s, scene, visible, lamp_visible, None)
}

/// [`shade_linear_lamps`] with the table [`LinearLight::sky_table`] names.
pub fn shade_linear_sky(
    s: &LinearSurface,
    scene: &LinearScene,
    visible: f32,
    lamp_visible: &dyn Fn(usize) -> f32,
    sky: Option<&SkyTable>,
) -> Vec3 {
    let l = scene.linear;
    let n = s.normal;
    if n.dot(n) < 1e-8 {
        return mul(s.albedo, l.ambient.mean()) * l.diffuse + s.emissive;
    }
    // Wet: surfaces facing up darken and turn glossy, as on the per-pixel
    // tier.
    let wet = scene.wetness.clamp(0.0, 1.0) * smoothstep(0.55, 0.9, n.y);
    let gloss = s.gloss.max(wet * 0.9);
    let v = (scene.eye - s.pos).normalized();
    let to_sun = -scene.sun_dir.normalized();
    let ndl = n.dot(to_sun).max(0.0);
    let sun = l.sun * visible;
    let keep = 1.0 - s.metal;
    let mut diffuse = l.ambient.eval(n) * l.reflection.ambient_kept(s.metal) + sun * (ndl * keep);
    let mut shine = Vec3::ZERO;
    // The share of the highlights that is the metal's own.
    let own = s.metal * l.metal_shine;
    let mut metals = Vec3::ZERO;
    if gloss > 0.0 && ndl > 0.0 {
        shine = sun * specular(n, to_sun, v, gloss);
    }
    if own > 0.0 {
        metals = sun * metal_highlight(n, to_sun, v, gloss);
    }
    for (i, light) in scene.locals.iter().enumerate() {
        let to = light.pos - s.pos;
        let d2 = to.dot(to);
        if d2 <= 0.0 {
            continue;
        }
        let mut k = l.falloff.distance(d2, light.radius) * lamp_intensity(light);
        if k <= 0.0 {
            continue;
        }
        let dir = to * (1.0 / sqrt(d2));
        if let LightKind::Spot {
            dir: axis,
            inner,
            outer,
        } = light.kind
        {
            let (co, inv) = spot_cone(inner, outer);
            k *= l
                .cone
                .at((-dir.dot(axis.normalized()) - co) * inv, l.falloff);
        }
        let c = linear(light.color) * (k * lamp_visible(i));
        let ndl = n.dot(dir).max(0.0);
        diffuse += c * (ndl * keep);
        if gloss > 0.0 && ndl > 0.0 {
            shine += c * specular(n, dir, v, gloss);
        }
        if own > 0.0 {
            metals += c * metal_highlight(n, dir, v, gloss);
        }
    }
    let mut highlights = mul(shine, Vec3::ONE + (s.albedo - Vec3::ONE) * s.metal);
    if own > 0.0 {
        highlights = highlights * (1.0 - own) + mul(metals, head_on(s.albedo, s.metal)) * own;
    }
    let lit = mul(s.albedo, diffuse) * (l.diffuse * (1.0 - 0.4 * wet)) + highlights + s.emissive;
    if !l.reflection.is_on() {
        return lit;
    }
    let f0 = head_on(s.albedo, s.metal);
    lit + (l.reflection).mirrored_by(sky, n, v, gloss, f0, s.metal)
}

/// The brightest [`metal_highlight`]: a polished metal's is a point far
/// brighter than any screen, and past this a strong light's would leave the
/// 16-bit floats the post stack draws into.
pub const BRIGHTEST_HIGHLIGHT: f32 = 1024.0;

/// The lobe [`LinearLight::metal_shine`] gives a metal: `D · V · (n·l)` of
/// the glTF 2.0 specification (appendix B: the GGX distribution and Smith's
/// masking, α = (1 − gloss)²), a white surface that faces the light being 1.
/// Its color is [`head_on`]: Schlick's rim is left out, a few percent of a
/// metal's.
pub fn metal_highlight(n: Vec3, l: Vec3, v: Vec3, gloss: f32) -> f32 {
    let nl = n.dot(l).max(0.0);
    if nl <= 0.0 {
        return 0.0;
    }
    let nv = n.dot(v).max(0.0);
    // 1 − (n·h)², which a sharp lobe reads near 0, where the subtraction
    // has no digits left.
    let across = n.cross((l + v).normalized());
    let far = across.dot(across).min(1.0);
    // A sharper lobe than this is under the cap anyway.
    let r = (1.0 - gloss).max(0.05);
    let a2 = (r * r) * (r * r);
    let d = far + (1.0 - far) * a2;
    let mask = |c: f32| sqrt(c * c * (1.0 - a2) + a2);
    let vis = 0.5 * nl / (nv * mask(nl) + nl * mask(nv));
    (a2 / (d * d) * vis).min(BRIGHTEST_HIGHLIGHT)
}

/// `c` under `fog` at view depth `z`, mixed in linear light.
pub fn fog_linear(c: Vec3, fog: &Fog, z: f32) -> Vec3 {
    if !fog.enabled() {
        return c;
    }
    let f = ((z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0);
    c + (linear(fog.color) - c) * f
}

/// The engine's Blinn-Phong lobe for `gloss` 0..1 (the per-pixel tier's:
/// not a physical model): how bright the light along `l` is toward the eye
/// along `v` on a surface facing `n`, all unit.
pub fn specular(n: Vec3, l: Vec3, v: Vec3, gloss: f32) -> f32 {
    let h = (l + v).normalized();
    let e = 8.0 + 248.0 * gloss * gloss;
    pow(n.dot(h).max(0.0), e) * gloss * (e + 8.0) / 64.0
}

/// How a pixel reads the sun's shadow map ([`crate::shadow::map_fit`]): a
/// grid of bilinear compares around the point pushed off its surface, then
/// faded out toward the shadow distance and the map's edge.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ShadowLookup {
    /// World to map: x, y −1..1, z 0..1 from the light.
    pub matrix: Mat34,
    /// Texels per side.
    pub size: u32,
    /// How far along the normal a point looks, world units.
    pub offset: f32,
    /// Map depth a point must be behind its caster by.
    pub bias: f32,
    /// Between two compares, map UV.
    pub spacing: f32,
    /// Compares per side.
    pub taps: u32,
    /// [`crate::ShadowSettings::distance`].
    pub distance: f32,
    /// Under a normal bias, whose points stay where they are: the map depth
    /// a surface at 45° to the sun gains across the whole map
    /// ([`crate::shadow::ShadowMapFit::across`]). The compares reach that
    /// much deeper over their own width, or a slope would shadow itself.
    /// 0: `offset` takes the point off its surface instead.
    pub across: f32,
}

impl ShadowLookup {
    /// The lookup of a map of `size` texels fitted as `fit`, filtered by
    /// `softness` over `taps` compares a side.
    pub fn new(
        fit: &crate::shadow::ShadowMapFit,
        size: u32,
        softness: u8,
        taps: u32,
        distance: f32,
    ) -> ShadowLookup {
        ShadowLookup {
            matrix: fit.matrix,
            size,
            offset: fit.texel,
            bias: fit.texel / fit.depth,
            spacing: (1.0 + softness as f32 / 255.0 * 1.5) / size.max(1) as f32,
            taps,
            distance,
            across: 0.0,
        }
    }

    /// The map depth a surface of normal `n` gains toward the sun from the
    /// point to the farthest texel its compares read, less what the light
    /// pass's slope bias already gives.
    fn rise(&self, n: Vec3, ndl: f32) -> f32 {
        if self.across <= 0.0 {
            return 0.0;
        }
        let texel = 1.0 / self.size.max(1) as f32;
        let reach = (self.taps as f32 - 1.0) * 0.5 * self.spacing + texel;
        let m = &self.matrix.m;
        let along = |r: [f32; 4]| Vec3::new(r[0], r[1], r[2]).dot(n).abs();
        let (x, y) = (along(m[0]), along(m[1]));
        self.across * (reach * (x + y) - 1.5 * texel * x.max(y)) / ndl.max(0.01)
    }

    /// How much of the sun reaches the point `pos` of unit normal `n` at
    /// view depth `z`, 0..1, for a shadow of `strength`. `depth(x, y)` is
    /// the map's texel (1 where nothing casts).
    pub fn visibility(
        &self,
        pos: Vec3,
        n: Vec3,
        to_sun: Vec3,
        z: f32,
        strength: f32,
        depth: &dyn Fn(i32, i32) -> f32,
    ) -> f32 {
        let ndl = n.dot(to_sun);
        if ndl <= 0.0 || z >= self.distance || strength <= 0.0 {
            return 1.0;
        }
        let Some((blocked, edge)) = self.blocked(pos, n, ndl, depth) else {
            return 1.0;
        };
        let fade = ((self.distance - z) / (0.2 * self.distance)).clamp(0.0, 1.0)
            * (1.0 - smoothstep(0.9, 1.0, edge));
        1.0 - strength.clamp(0.0, 1.0) * blocked * fade
    }

    /// The share of the compares the point fails, and how far out in the
    /// map it lands (1 on its edge); `None` outside the map. `ndl` is the
    /// positive cosine to the sun.
    pub(crate) fn blocked(
        &self,
        pos: Vec3,
        n: Vec3,
        ndl: f32,
        depth: &dyn Fn(i32, i32) -> f32,
    ) -> Option<(f32, f32)> {
        // Off the surface by more the more it slopes away from the light.
        let m = self
            .matrix
            .transform_point(pos + n * (self.offset * (2.0 - ndl)));
        let edge = m.x.abs().max(m.y.abs());
        if edge >= 1.0 || m.z >= 1.0 {
            return None;
        }
        let reference = m.z - self.bias - self.rise(n, ndl);
        let (u, v) = (m.x * 0.5 + 0.5, 0.5 - m.y * 0.5);
        let half = (self.taps as f32 - 1.0) * 0.5;
        let mut lit = 0.0;
        for j in 0..self.taps {
            for i in 0..self.taps {
                let du = (i as f32 - half) * self.spacing;
                let dv = (j as f32 - half) * self.spacing;
                let s = self.size as f32;
                lit += bilinear_compare((u + du) * s, (v + dv) * s, self.size, reference, depth);
            }
        }
        Some((1.0 - lit / (self.taps * self.taps) as f32, edge))
    }
}

/// One bilinear compare of a depth map of `size` texels a side: the share
/// of the four texels around (`x`, `y`), in texels, that are not in front
/// of `reference`.
pub(crate) fn bilinear_compare(
    x: f32,
    y: f32,
    size: u32,
    reference: f32,
    depth: &dyn Fn(i32, i32) -> f32,
) -> f32 {
    let (x, y) = (x - 0.5, y - 0.5);
    let floor = |v: f32| {
        let i = v as i32;
        if (i as f32) > v { i - 1 } else { i }
    };
    let (x0, y0) = (floor(x), floor(y));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let top = size as i32 - 1;
    let lit = |x: i32, y: i32| {
        let d = depth(x.clamp(0, top), y.clamp(0, top));
        if reference <= d { 1.0 } else { 0.0 }
    };
    let row = |y| lit(x0, y) * (1.0 - fx) + lit(x0 + 1, y) * fx;
    row(y0) * (1.0 - fy) + row(y0 + 1) * fy
}

/// A color's RGB in linear light.
pub fn linear(c: Color) -> Vec3 {
    let f = |v: u8| decode(v as f32 / 255.0);
    Vec3::new(f(c.r), f(c.g), f(c.b))
}

/// The light a draw's `emissive` gives at `strength`
/// ([`crate::ModelParams::emissive_strength`]): the display-encoded product
/// [`crate::surface::glow`], decoded. The strength multiplies *before* the
/// decode, as it does under the base light, so one material gives the same
/// light in both: white at 4 is about 25, not 4.
pub fn emission(emissive: Color, strength: EmissiveStrength) -> Vec3 {
    let [r, g, b] = crate::surface::glow(emissive, strength);
    Vec3::new(decode(r), decode(g), decode(b))
}

/// Linear light as the color a screen shows, clamped at white, opaque.
pub fn display(l: Vec3) -> Color {
    let f = |v: f32| (encode(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8;
    Color::rgb(f(l.x), f(l.y), f(l.z))
}

/// `src` over `dst` in linear light, by `src`'s straight alpha:
/// `src·a + dst·(1 − a)` ([`crate::Blend::Alpha`] under [`LinearBlend`]).
/// Alpha itself is a share, never encoded.
pub fn over(dst: Color, src: Color) -> Color {
    let a = src.a as f32 / 255.0;
    display(linear(src) * a + linear(dst) * (1.0 - a))
}

/// `src` added to `dst` in linear light: `dst + src·a`
/// ([`crate::Blend::Add`] under [`LinearBlend`]). It passes white only
/// where the target does (the post stack's scene); a screen stops there.
pub fn add(dst: Color, src: Color) -> Color {
    let a = src.a as f32 / 255.0;
    display(linear(dst) + linear(src) * a)
}

/// `src` multiplied over `dst` in linear light: `dst · (src·a + 1 − a)`
/// ([`crate::Blend::Multiply`] under [`LinearBlend`], issue #222, ADR 0085).
/// White or zero alpha leaves `dst` unchanged; full-alpha black yields black.
pub fn multiply(dst: Color, src: Color) -> Color {
    let a = src.a as f32 / 255.0;
    let one = 1.0 - a;
    let by = linear(src) * a + Vec3::new(one, one, one);
    display(mul(linear(dst), by))
}

/// A premultiplied source over `dst` in linear light: `src + dst·(1 − a)`,
/// where `src` is *linear light already times `a`*. The engine's colors
/// and textures are straight, so no draw takes this form; it is what a
/// premultiplied source has to mean for [`over`] to give the same picture,
/// and what a black draw of alpha `a` followed by an additive one gives.
/// An image whose **encoded** values were multiplied by alpha is another
/// thing: divide them by alpha first ([`straight`]).
pub fn over_premultiplied(dst: Color, src: Vec3, a: f32) -> Color {
    display(src + linear(dst) * (1.0 - a.clamp(0.0, 1.0)))
}

/// The straight color of a texel whose encoded values were multiplied by
/// its alpha (what most image tools call premultiplied): what to bake such
/// a picture as. Transparent black where the alpha is 0.
pub fn straight(encoded_premultiplied: Color) -> Color {
    let Color { r, g, b, a } = encoded_premultiplied;
    if a == 0 {
        return Color::TRANSPARENT;
    }
    let f = |v: u8| ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
    Color::rgba(f(r), f(g), f(b), a)
}

fn mul(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x * b.x, a.y * b.y, a.z * b.z)
}

fn max0(v: Vec3) -> Vec3 {
    Vec3::new(v.x.max(0.0), v.y.max(0.0), v.z.max(0.0))
}

pub(crate) fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
