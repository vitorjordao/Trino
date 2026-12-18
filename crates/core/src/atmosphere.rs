//! Atmosphere: exponential height fog lit by the sun (aerial perspective)
//! and sun shafts, over the finished 3D (ADR 0048, Bongo-Kart #84, #91).
//!
//! The air between the eye and what it sees: far things fade into a haze
//! that warms toward the sun, valleys fill with it and peaks stay clear,
//! and the sky gathers a halo around the sun. Optionally, light shafts
//! radiate from the sun past whatever stands in front of it.
//!
//! Where it runs ([`crate::Caps::atmosphere`]):
//!
//! - **PC native and the Web:** a full-screen pass after the frame's last
//!   3D draw (opaque, translucent, water, AO and the shadow map composited)
//!   and before the post stack and the 2D on top of it. It reads the depth
//!   buffer, so a pixel's distance and height are exact per pixel.
//! - **The consoles and the PC's console profiles:** nothing. Their air is
//!   the per-vertex distance fog of [`crate::render3d::Fog`], which every
//!   target draws; a game keeps it for them and may lower it where the
//!   atmosphere runs.
//!
//! [`Atmosphere::opacity`] and [`Atmosphere::apply`] are the CPU reference
//! of the pass (the PC renderer's tests hold the shader to them).
//!
//! ```ignore
//! r.set_camera(&camera);
//! r.set_light(&sun);                 // the sun is toward -sun.dir
//! r.set_atmosphere(Some(&Atmosphere { shafts: 0.4, ..Atmosphere::DEFAULT }));
//! ```
//!
//! **A rotated world.** The height is measured along [`Atmosphere::up`]
//! from [`Atmosphere::origin_height`]: a game that draws its world turned
//! around the camera (the eye at the origin, the camera's up as +Y) gives
//! the real up in that space and the eye's real height, and the fog stays
//! level with the world (`Atmosphere::DEFAULT.with_frame(up, eye_height)`).

use crate::math::{Color, Vec3};
use crate::post::{exp2, pow};

/// Height fog with the sun's scattering, and sun shafts
/// ([`crate::Renderer::set_atmosphere`]). Distances are in world units
/// (meters).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Atmosphere {
    /// The fog looking away from the sun.
    pub color: Color,
    /// The fog looking straight at the sun (the forward scattering of
    /// haze, Mie's lobe); the sky around the sun takes it as a halo.
    pub sun_color: Color,
    /// How tight the sun's lobe is: the exponent of `cos(angle to the
    /// sun)`. 8 is a wide glow, 64 a tight one.
    pub sun_power: f32,
    /// Extinction per meter at [`Atmosphere::base_height`].
    pub density: f32,
    /// How fast the density falls with height, per meter: `density ·
    /// e^(−falloff · (h − base_height))`. 0 is a fog of the same density
    /// at every height.
    pub falloff: f32,
    /// The world height where the density is [`Atmosphere::density`].
    pub base_height: f32,
    /// The distance from the eye where the fog starts: what is nearer
    /// stays clear (the track in front of the kart).
    pub start: f32,
    /// The most a pixel fades into the fog, 0..1: the far silhouettes stay.
    pub max_opacity: f32,
    /// Pixels of sky (nothing drawn, or drawn farther than this) count as
    /// this far away.
    pub sky_distance: f32,
    /// The most a pixel of sky fades into the fog, 0..1 (the default's is
    /// its `max_opacity`: the sky is air too). Lower keeps a painted sky
    /// (gradients, a sunset's glow, stars) and still hazes what is drawn in
    /// front of it.
    pub sky_opacity: f32,
    /// Strength of the sun shafts, 0..1 (0: none).
    pub shafts: f32,
    /// The world's up in the renderer's world space (normalized when
    /// clamped; a zero vector means +Y).
    pub up: Vec3,
    /// The world height of the renderer's origin: a point `p` stands at
    /// `origin_height + up · p`.
    pub origin_height: f32,
    /// Toward the sun in the renderer's world space (any length): where
    /// the fog warms and the shafts start. A zero vector means the
    /// light's (`−Light::dir`). A game that paints its sun disc away from
    /// its light (lower, to keep it in the picture) gives the disc's
    /// direction, so the glow and the shafts come from what is seen.
    pub sun: Vec3,
}

impl Atmosphere {
    /// A clear day: a pale blue haze on the horizon warming toward the
    /// sun, the zenith clear, no shafts.
    pub const DEFAULT: Atmosphere = Atmosphere {
        color: Color::rgb(182, 200, 224),
        sun_color: Color::rgb(255, 228, 182),
        sun_power: 12.0,
        density: 0.003,
        falloff: 0.04,
        base_height: 0.0,
        start: 15.0,
        max_opacity: 0.92,
        sky_distance: 1500.0,
        sky_opacity: 0.92,
        shafts: 0.0,
        up: Vec3::new(0.0, 1.0, 0.0),
        origin_height: 0.0,
        sun: Vec3::ZERO,
    };

    /// A low sun: a thicker warm haze, a tight bright lobe and shafts.
    pub const DUSK: Atmosphere = Atmosphere {
        color: Color::rgb(150, 140, 170),
        sun_color: Color::rgb(255, 176, 104),
        sun_power: 24.0,
        density: 0.005,
        falloff: 0.03,
        shafts: 0.5,
        ..Atmosphere::DEFAULT
    };

    /// Mist lying in the low ground: dense at the base, gone 60 m above it.
    pub const VALLEY_MIST: Atmosphere = Atmosphere {
        color: Color::rgb(206, 214, 222),
        sun_color: Color::rgb(255, 240, 214),
        sun_power: 8.0,
        density: 0.02,
        falloff: 0.08,
        start: 8.0,
        max_opacity: 0.97,
        sky_opacity: 0.97,
        ..Atmosphere::DEFAULT
    };

    /// The same air measured in a turned world: `up` is the world's up in
    /// the renderer's world space, `origin_height` the world height of its
    /// origin (the eye's, when the camera sits there).
    pub const fn with_frame(self, up: Vec3, origin_height: f32) -> Atmosphere {
        Atmosphere {
            up,
            origin_height,
            ..self
        }
    }

    /// The same air with its sun toward `toward` (the renderer's world
    /// space, any length; zero: the light's).
    pub const fn with_sun(self, toward: Vec3) -> Atmosphere {
        Atmosphere {
            sun: toward,
            ..self
        }
    }

    /// Toward the sun, a unit vector: [`Atmosphere::sun`], or away from
    /// the light's direction `light_dir` when it is zero.
    pub fn to_sun(&self, light_dir: Vec3) -> Vec3 {
        let s = self.sun;
        let l2 = s.dot(s);
        if l2 > 1e-12 && l2.is_finite() {
            s.normalized()
        } else {
            (-light_dir).normalized()
        }
    }

    /// Every field in its range; a NaN takes the default's value, a zero
    /// `up` becomes +Y, a `sun` with a NaN the light's.
    pub fn clamped(&self) -> Atmosphere {
        let d = Atmosphere::DEFAULT;
        let fix = |v: f32, lo: f32, hi: f32, def: f32| {
            if v.is_nan() { def } else { v.clamp(lo, hi) }
        };
        let len2 = self.up.dot(self.up);
        let up = if len2.is_nan() {
            Vec3::ZERO
        } else if (len2 - 1.0).abs() <= 1e-5 {
            // Already a unit vector: kept as is (clamping twice changes
            // nothing).
            self.up
        } else {
            self.up.normalized()
        };
        Atmosphere {
            color: self.color,
            sun_color: self.sun_color,
            sun_power: fix(self.sun_power, 1.0, 1024.0, d.sun_power),
            density: fix(self.density, 0.0, 10.0, d.density),
            falloff: fix(self.falloff, 0.0, 10.0, d.falloff),
            base_height: fix(self.base_height, -1e6, 1e6, d.base_height),
            start: fix(self.start, 0.0, 1e6, d.start),
            max_opacity: fix(self.max_opacity, 0.0, 1.0, d.max_opacity),
            sky_distance: fix(self.sky_distance, 1.0, 1e6, d.sky_distance),
            sky_opacity: fix(self.sky_opacity, 0.0, 1.0, d.sky_opacity),
            shafts: fix(self.shafts, 0.0, 1.0, d.shafts),
            up: if up == Vec3::ZERO { d.up } else { up },
            origin_height: fix(self.origin_height, -1e6, 1e6, d.origin_height),
            sun: if self.sun.dot(self.sun).is_finite() {
                self.sun
            } else {
                Vec3::ZERO
            },
        }
    }

    /// Does the pass draw anything: some fog, or some shafts.
    pub fn is_on(&self) -> bool {
        (self.density > 0.0 && self.max_opacity > 0.0) || self.shafts > 0.0
    }

    /// The world height of a point of the renderer's world space.
    pub fn height_of(&self, p: Vec3) -> f32 {
        self.origin_height + self.up.dot(p)
    }

    /// The fog's optical depth (its extinction integrated) along a ray
    /// from an eye at world height `eye_height`, rising `rise` meters per
    /// meter (the ray's unit direction · [`Atmosphere::up`]), from
    /// [`Atmosphere::start`] to `distance` (at most
    /// [`Atmosphere::sky_distance`]).
    ///
    /// The closed form of `∫ density · e^(−falloff · (h(t) − base)) dt`
    /// with `h(t) = eye_height + rise · t`: from the start point's height
    /// `h_s`, over the length `L`, `density · e^(−falloff · (h_s − base))
    /// · L · (1 − e^(−x)) / x` with `x = falloff · rise · L`; a nearly
    /// level ray (`|x|` below [`SERIES_BELOW`]) takes the series
    /// `1 − x/2 + x²/6 − …`, no division. The
    /// exponents are clamped and the result capped at 64 (fully opaque
    /// long before): the shader does the same, and nothing overflows.
    pub fn optical_depth(&self, eye_height: f32, rise: f32, distance: f32) -> f32 {
        let len = distance.min(self.sky_distance) - self.start;
        // False for a NaN as well.
        let has_length = len > 0.0;
        if !has_length || distance.is_nan() || eye_height.is_nan() || rise.is_nan() {
            return 0.0;
        }
        let h = eye_height + rise * self.start - self.base_height;
        let k = (-self.falloff * h).clamp(-80.0, 40.0);
        let x = self.falloff * rise * len;
        let f = if x.abs() < SERIES_BELOW {
            series(x)
        } else {
            (1.0 - exp((-x).min(80.0))) / x
        };
        let od = self.density * exp(k) * len * f.min(1e6);
        if od.is_nan() { 0.0 } else { od.min(64.0) }
    }

    /// How much of a pixel the fog covers, 0 to [`Atmosphere::max_opacity`]
    /// ([`Atmosphere::sky_opacity`] for the sky): `1 − e^(−optical depth)`
    /// for an eye at `eye_height` looking along `dir` (any length) at
    /// something `distance` away (`f32::INFINITY` or anything at or past
    /// [`Atmosphere::sky_distance`]: the sky).
    pub fn opacity(&self, eye_height: f32, dir: Vec3, distance: f32) -> f32 {
        let rise = self.up.dot(dir.normalized());
        let od = self.optical_depth(eye_height, rise, distance);
        let cap = if distance.is_nan() || distance >= self.sky_distance {
            self.sky_opacity
        } else {
            self.max_opacity
        };
        (1.0 - exp(-od)).clamp(0.0, cap)
    }

    /// The sun's share of the fog's color looking along `dir`, with the
    /// sun toward `to_sun` (both any length): `max(cos, 0)^sun_power`.
    pub fn sun_amount(&self, dir: Vec3, to_sun: Vec3) -> f32 {
        let c = dir.normalized().dot(to_sun.normalized());
        if c.is_nan() {
            return 0.0;
        }
        pow(c.max(0.0), self.sun_power).min(1.0)
    }

    /// The fog's color looking along `dir`, 0..1 per channel:
    /// [`Atmosphere::color`] mixed toward [`Atmosphere::sun_color`] by
    /// [`Atmosphere::sun_amount`].
    pub fn fog_rgb(&self, dir: Vec3, to_sun: Vec3) -> [f32; 3] {
        let s = self.sun_amount(dir, to_sun);
        let a = rgb(self.color);
        let b = rgb(self.sun_color);
        [
            a[0] + (b[0] - a[0]) * s,
            a[1] + (b[1] - a[1]) * s,
            a[2] + (b[2] - a[2]) * s,
        ]
    }

    /// The pass on one pixel (shafts aside): `scene` (0..1) seen from
    /// `eye` along `dir` at `distance` (`None`: the sky), the sun toward
    /// `to_sun`. `scene · (1 − a) + fog · a`.
    pub fn apply(
        &self,
        scene: [f32; 3],
        eye: Vec3,
        dir: Vec3,
        distance: Option<f32>,
        to_sun: Vec3,
    ) -> [f32; 3] {
        let dist = distance.unwrap_or(f32::INFINITY);
        let a = self.opacity(self.height_of(eye), dir, dist);
        let fog = self.fog_rgb(dir, to_sun);
        [
            scene[0] * (1.0 - a) + fog[0] * a,
            scene[1] * (1.0 - a) + fog[1] * a,
            scene[2] * (1.0 - a) + fog[2] * a,
        ]
    }
}

impl Default for Atmosphere {
    fn default() -> Self {
        Atmosphere::DEFAULT
    }
}

/// Where the sun shafts radiate from and how strong they may be: the sun's
/// position on a `size` picture (pixels, y down) for a camera of focal
/// length `focal` (pixels), the sun toward `sun_view` in view space (x
/// right, y up, z forward), and a fade that is 1 while the sun is on the
/// screen, falls smoothly to 0 as it moves on past an edge by half the
/// screen's size (a smoothstep over [`SHAFT_FADE`] half-screens) and is 0
/// behind the camera: continuous as the camera turns, so the shafts never
/// pop. The position is kept finite (clamped a few screens out) where the
/// fade is already 0.
pub fn sun_on_screen(sun_view: Vec3, focal: f32, size: (f32, f32)) -> ([f32; 2], f32) {
    let (cx, cy) = (size.0 * 0.5, size.1 * 0.5);
    let s = sun_view.normalized();
    // Every comparison is false for a NaN: then there is no sun either.
    let seen = s.z > 1e-4 && focal > 0.0 && cx > 0.0 && cy > 0.0;
    if !seen {
        return ([cx, cy], 0.0);
    }
    let x = cx + s.x * focal / s.z;
    let y = cy - s.y * focal / s.z;
    // Half-screens from the center along the farther axis: 1 at an edge.
    let e = ((x - cx).abs() / cx).max((y - cy).abs() / cy);
    let t = ((e - 1.0) / SHAFT_FADE).clamp(0.0, 1.0);
    let fade = 1.0 - t * t * (3.0 - 2.0 * t);
    let pos = [
        x.clamp(-4.0 * size.0, 5.0 * size.0),
        y.clamp(-4.0 * size.1, 5.0 * size.1),
    ];
    (pos, if fade.is_nan() { 0.0 } else { fade })
}

/// How far past the screen's edge the sun shafts fade out, in half-screens
/// ([`sun_on_screen`]).
pub const SHAFT_FADE: f32 = 1.0;

/// Below this `|x|` the optical depth's `(1 − e^(−x)) / x` takes its
/// series: no division by a level ray's zero, and none of the cancellation
/// `1 − e^(−x)` has for a small `x` (the shader uses the same split).
pub const SERIES_BELOW: f32 = 0.05;

/// `(1 − e^(−x)) / x` by its series to `x⁵`: within 1e-11 below
/// [`SERIES_BELOW`].
fn series(x: f32) -> f32 {
    1.0 - x * (0.5 - x * (1.0 / 6.0 - x * (1.0 / 24.0 - x * (1.0 / 120.0 - x / 720.0))))
}

/// e^x (`no_std`).
fn exp(x: f32) -> f32 {
    exp2(x * core::f32::consts::LOG2_E)
}

fn rgb(c: Color) -> [f32; 3] {
    [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

    /// The density integrated by small steps (the closed form's oracle).
    fn numeric(a: &Atmosphere, eye_h: f32, rise: f32, dist: f32) -> f64 {
        let end = dist.min(a.sky_distance) as f64;
        let start = a.start as f64;
        if end <= start {
            return 0.0;
        }
        let n = 200_000;
        let dt = (end - start) / n as f64;
        let mut sum = 0.0;
        for i in 0..n {
            let t = start + (i as f64 + 0.5) * dt;
            let h = eye_h as f64 + rise as f64 * t - a.base_height as f64;
            sum += a.density as f64 * (-(a.falloff as f64) * h).exp() * dt;
        }
        sum
    }

    #[test]
    fn the_closed_form_matches_a_numeric_integral() {
        let a = Atmosphere::DEFAULT;
        for (eye_h, rise, dist) in [
            (2.0, 0.0, 400.0),
            (2.0, 0.05, 900.0),
            (2.0, -0.05, 300.0),
            (40.0, -0.2, 250.0),
            (120.0, 0.6, 1400.0),
            (-30.0, 0.01, 800.0),
            (5.0, 1.0, 1500.0),
            (5.0, -1.0, 60.0),
        ] {
            let got = a.optical_depth(eye_h, rise, dist) as f64;
            let want = numeric(&a, eye_h, rise, dist);
            assert!(
                (got - want).abs() <= 2e-4 * want.max(1.0),
                "h {eye_h} rise {rise} dist {dist}: {got} vs {want}"
            );
        }
        // A homogeneous fog (no falloff): density times length.
        let flat = Atmosphere {
            falloff: 0.0,
            ..Atmosphere::DEFAULT
        };
        let od = flat.optical_depth(10.0, 0.3, 515.0);
        assert!((od - 0.003 * 500.0).abs() < 1e-4, "{od}");
    }

    #[test]
    fn level_rays_need_no_division_and_stay_continuous() {
        let a = Atmosphere::DEFAULT;
        let level = a.optical_depth(3.0, 0.0, 800.0);
        assert!(level.is_finite() && level > 0.0);
        // Either side of the series' threshold (and of zero, where it is
        // the series both ways): the same curve.
        let len = 800.0 - a.start;
        for edge in [SERIES_BELOW, -SERIES_BELOW, 0.0] {
            let rise = edge / (a.falloff * len);
            let below = a.optical_depth(3.0, rise * (1.0 - 1e-4) - 1e-9, 800.0);
            let above = a.optical_depth(3.0, rise * (1.0 + 1e-4) + 1e-9, 800.0);
            assert!(below.is_finite() && above.is_finite());
            assert!(
                (below - above).abs() < 1e-4 * level,
                "edge {edge}: {below} vs {above}"
            );
        }
        // The series agrees with the closed form where both hold.
        for x in [0.01f32, 0.03, 0.049, -0.02, -0.049] {
            let closed = (1.0 - (-x as f64).exp()) / x as f64;
            assert!((series(x) as f64 - closed).abs() < 5e-7, "{x}");
        }
        // Rising rays meet thinner air: less fog than the level one.
        assert!(a.optical_depth(3.0, 0.1, 800.0) < level);
        assert!(a.optical_depth(3.0, -0.1, 800.0) > level);
    }

    #[test]
    fn far_fogs_more_than_near_and_never_past_the_cap() {
        let a = Atmosphere::DEFAULT;
        let dir = Vec3::new(0.0, 0.0, 1.0);
        let mut prev = 0.0;
        for d in [10.0, 20.0, 50.0, 100.0, 300.0, 800.0, 1500.0, 1e9] {
            let o = a.opacity(2.0, dir, d);
            assert!(o >= prev, "{d}: {o} < {prev}");
            assert!(o <= a.max_opacity);
            prev = o;
        }
        // The sky (infinitely far) counts as `sky_distance`.
        assert_eq!(
            a.opacity(2.0, dir, f32::INFINITY),
            a.opacity(2.0, dir, a.sky_distance)
        );
        // A thick fog stops at max_opacity.
        let thick = Atmosphere {
            density: 1.0,
            ..Atmosphere::DEFAULT
        };
        assert_eq!(thick.opacity(2.0, dir, 1000.0), thick.max_opacity);
        // The sky stops at its own cap, what is drawn at max_opacity.
        let kept = Atmosphere {
            sky_opacity: 0.25,
            ..thick
        };
        assert_eq!(kept.opacity(2.0, dir, f32::INFINITY), 0.25);
        assert_eq!(kept.opacity(2.0, dir, kept.sky_distance), 0.25);
        assert_eq!(kept.opacity(2.0, dir, 1000.0), thick.max_opacity);
    }

    #[test]
    fn nothing_fogs_before_the_start() {
        let a = Atmosphere::DEFAULT;
        let dir = Vec3::new(0.3, -0.1, 1.0);
        assert_eq!(a.opacity(2.0, dir, 0.0), 0.0);
        assert_eq!(a.opacity(2.0, dir, a.start), 0.0);
        assert!(a.opacity(2.0, dir, a.start + 50.0) > 0.0);
        // Moving the start out clears more of the near ground.
        let later = Atmosphere {
            start: 60.0,
            ..Atmosphere::DEFAULT
        };
        assert!(later.opacity(2.0, dir, 100.0) < a.opacity(2.0, dir, 100.0));
    }

    #[test]
    fn valleys_fill_and_peaks_stay_clear() {
        let a = Atmosphere::VALLEY_MIST;
        let level = Vec3::new(0.0, 0.0, 1.0);
        // The same distance, level rays at the valley's floor and at a peak.
        let low = a.opacity(1.0, level, 300.0);
        let high = a.opacity(80.0, level, 300.0);
        assert!(low > 0.8 && high < 0.1, "low {low} high {high}");
        // From the peak, looking down into the valley fogs more than
        // looking across.
        let down = Vec3::new(0.0, -0.25, 1.0);
        assert!(a.opacity(80.0, down, 300.0) > high);
    }

    #[test]
    fn the_fog_warms_toward_the_sun_and_the_sky_gets_a_halo() {
        let a = Atmosphere::DEFAULT;
        let sun = Vec3::new(0.0, 0.1, 1.0);
        let toward = a.fog_rgb(Vec3::new(0.0, 0.1, 1.0), sun);
        let away = a.fog_rgb(Vec3::new(0.0, 0.1, -1.0), sun);
        // Warmer: more red than blue toward the sun.
        assert!(toward[0] - toward[2] > away[0] - away[2] + 0.2);
        assert_eq!(away, rgb(a.color));
        assert!(a.sun_amount(sun, sun) > 0.999);
        // The sky beside the sun is nearer its color than the sky 40° off.
        let sky = [0.3, 0.5, 0.9];
        let eye = Vec3::new(0.0, 2.0, 0.0);
        let near = a.apply(sky, eye, Vec3::new(0.05, 0.1, 1.0), None, sun);
        let far = a.apply(sky, eye, Vec3::new(0.8, 0.1, 1.0), None, sun);
        assert!(near[0] > far[0] + 0.05, "{near:?} vs {far:?}");
        assert!(near[0] - near[2] > far[0] - far[2] + 0.1);
    }

    #[test]
    fn a_turned_world_measures_the_same_heights() {
        // The world turned so the camera looks down +Z with its up +Y, the
        // eye at the origin (Bongo Kart's `View`): `up` is the world's up
        // in that space, `origin_height` the eye's height.
        let world = Atmosphere::VALLEY_MIST;
        let eye = Vec3::new(10.0, 25.0, -40.0);
        let p = Vec3::new(60.0, 4.0, 200.0);
        let dir = p - eye;
        let dist = crate::math3d::sqrt(dir.dot(dir));
        let want = world.opacity(world.height_of(eye), dir, dist);
        // A 30° roll and a yaw: right, up and forward in the world.
        let (s, c) = (0.5f32, 0.866_025_4f32);
        let right = Vec3::new(c, s, 0.0);
        let cam_up = Vec3::new(-s, c, 0.0);
        let fwd = right.cross(cam_up);
        let to_view = |v: Vec3| Vec3::new(right.dot(v), cam_up.dot(v), fwd.dot(v));
        let turned = world.with_frame(to_view(UP), eye.y).clamped();
        let got = turned.opacity(turned.height_of(Vec3::ZERO), to_view(dir), dist);
        assert!((got - want).abs() < 1e-4, "{got} vs {want}");
        assert!((turned.height_of(to_view(p - eye)) - p.y).abs() < 1e-3);
    }

    #[test]
    fn nan_and_wild_fields_fall_back_or_clamp() {
        let wild = Atmosphere {
            sun_power: f32::NAN,
            density: -1.0,
            falloff: f32::NAN,
            base_height: f32::NAN,
            start: -5.0,
            max_opacity: 3.0,
            sky_distance: 0.0,
            sky_opacity: f32::NAN,
            shafts: 7.0,
            up: Vec3::new(f32::NAN, 1.0, 0.0),
            origin_height: f32::NAN,
            sun: Vec3::new(f32::NAN, 0.0, 1.0),
            ..Atmosphere::DEFAULT
        }
        .clamped();
        assert_eq!(wild.sun, Vec3::ZERO);
        let d = Atmosphere::DEFAULT;
        assert_eq!(wild.sun_power, d.sun_power);
        assert_eq!(wild.density, 0.0);
        assert_eq!(wild.falloff, d.falloff);
        assert_eq!(wild.base_height, 0.0);
        assert_eq!(wild.start, 0.0);
        assert_eq!(wild.max_opacity, 1.0);
        assert_eq!(wild.sky_distance, 1.0);
        assert_eq!(wild.sky_opacity, d.sky_opacity);
        assert_eq!(wild.shafts, 1.0);
        assert_eq!(wild.up, UP);
        assert_eq!(wild.origin_height, 0.0);
        assert_eq!(d.clamped(), d);
        // A zero up is +Y; another up is normalized.
        let zero = Atmosphere {
            up: Vec3::ZERO,
            ..d
        };
        assert_eq!(zero.clamped().up, UP);
        let long = Atmosphere {
            up: Vec3::new(0.0, 0.0, 4.0),
            ..d
        };
        assert!((long.clamped().up.z - 1.0).abs() < 1e-5);
        // NaN inputs to the reference: no fog, never NaN.
        let a = d;
        let dir = Vec3::new(0.0, 0.0, 1.0);
        assert_eq!(a.opacity(f32::NAN, dir, 100.0), 0.0);
        assert_eq!(a.opacity(2.0, dir, f32::NAN), 0.0);
        assert_eq!(a.opacity(2.0, Vec3::new(f32::NAN, 0.0, 1.0), 100.0), 0.0);
        assert_eq!(a.sun_amount(Vec3::new(f32::NAN, 0.0, 0.0), dir), 0.0);
        // Extreme air never overflows to NaN or past the cap.
        let extreme = Atmosphere {
            density: 10.0,
            falloff: 10.0,
            base_height: 1e6,
            ..d
        }
        .clamped();
        for rise in [-1.0, -0.01, 0.0, 0.01, 1.0] {
            let od = extreme.optical_depth(-1e6, rise, 1e6);
            assert!(od.is_finite() && (0.0..=64.0).contains(&od), "{od}");
        }
    }

    #[test]
    fn the_sun_is_the_lights_unless_given() {
        let light = Vec3::new(0.0, -0.8, 0.6);
        let d = Atmosphere::DEFAULT;
        let away = d.to_sun(light);
        assert!(
            {
                let e = away - Vec3::new(0.0, 0.8, -0.6);
                e.dot(e) < 1e-10
            },
            "{away:?}"
        );
        // A painted sun lower than the light: the air takes the disc's.
        let low = d.with_sun(Vec3::new(0.0, 0.2, -2.0)).clamped();
        let to = low.to_sun(light);
        assert!((to.dot(to) - 1.0).abs() < 1e-5);
        assert!(to.y < 0.15 && to.z < -0.95, "{to:?}");
        // Zero or broken: back to the light.
        assert_eq!(d.with_sun(Vec3::ZERO).to_sun(light), away);
        let broken = d.with_sun(Vec3::new(f32::INFINITY, 0.0, 0.0)).clamped();
        assert_eq!(broken.to_sun(light), away);
    }

    #[test]
    fn on_when_there_is_fog_or_shafts() {
        assert!(Atmosphere::DEFAULT.is_on());
        let none = Atmosphere {
            density: 0.0,
            ..Atmosphere::DEFAULT
        };
        assert!(!none.is_on());
        assert!(
            Atmosphere {
                shafts: 0.3,
                ..none
            }
            .is_on()
        );
        assert!(
            !Atmosphere {
                max_opacity: 0.0,
                ..Atmosphere::DEFAULT
            }
            .is_on()
        );
        for p in [
            Atmosphere::DEFAULT,
            Atmosphere::DUSK,
            Atmosphere::VALLEY_MIST,
        ] {
            assert_eq!(p.clamped(), p);
        }
    }

    #[test]
    fn the_sun_fades_off_the_screen_without_a_jump() {
        let size = (320.0, 180.0);
        let focal = 156.0;
        // Straight ahead: the center, full strength.
        let (pos, fade) = sun_on_screen(Vec3::new(0.0, 0.0, 1.0), focal, size);
        assert_eq!((pos, fade), ([160.0, 90.0], 1.0));
        // Behind the camera: nothing.
        assert_eq!(sun_on_screen(Vec3::new(0.0, 0.2, -1.0), focal, size).1, 0.0);
        // A full turn of the camera in small steps: the fade is 1 on the
        // screen, 0 behind, and never jumps between.
        let mut prev = None;
        let mut seen = (false, false);
        for i in 0..=3600 {
            let yaw = i as f32 / 3600.0 * core::f32::consts::TAU;
            let s = Vec3::new(crate::math3d::sin(yaw), 0.15, crate::math3d::cos(yaw));
            let (pos, fade) = sun_on_screen(s, focal, size);
            assert!(pos[0].is_finite() && pos[1].is_finite());
            assert!((0.0..=1.0).contains(&fade));
            seen.0 |= fade == 1.0;
            seen.1 |= fade == 0.0;
            if let Some(p) = prev {
                let jump: f32 = fade - p;
                assert!(jump.abs() < 0.05, "step {i}: {p} -> {fade}");
            }
            prev = Some(fade);
        }
        assert!(seen.0 && seen.1);
    }
}
