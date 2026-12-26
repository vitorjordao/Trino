//! The linear-light tier's CPU reference (`trino_core::lit`, issue #185,
//! ADR 0067) against sums done by hand.

use trino_core::lit::{
    Ambient, AmbientSh, ConeFade, LinearLight, LinearScene, LinearSurface, LocalFalloff,
    ShadowLookup, display, emission, fog_linear, linear, shade_linear,
};
use trino_core::shadow::map_fit;
use trino_core::{Camera3, Color, EmissiveStrength, Fog, Light, LocalLight, Vec3};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const DOWN: Vec3 = Vec3::new(0.0, -1.0, 0.0);
const SIDE: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const RED: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const GREEN: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const BLUE: Vec3 = Vec3::new(0.0, 0.0, 1.0);

#[track_caller]
fn near(a: Vec3, b: Vec3, eps: f32) {
    let d = a - b;
    let worst = d.x.abs().max(d.y.abs()).max(d.z.abs());
    assert!(worst <= eps, "{a:?} vs {b:?} ({worst})");
}

fn v(x: f32) -> Vec3 {
    Vec3::new(x, x, x)
}

/// A matte point at the origin facing up.
fn floor(albedo: Vec3) -> LinearSurface {
    LinearSurface {
        pos: Vec3::ZERO,
        normal: UP,
        albedo,
        emissive: Vec3::ZERO,
        gloss: 0.0,
        metal: 0.0,
    }
}

fn scene<'a>(linear: &'a LinearLight, locals: &'a [LocalLight]) -> LinearScene<'a> {
    LinearScene {
        linear,
        sun_dir: DOWN,
        locals,
        wetness: 0.0,
        eye: Vec3::new(0.0, 5.0, -5.0),
    }
}

#[test]
fn the_sum_is_albedo_times_light_and_passes_one() {
    let l = LinearLight {
        sun: Vec3::new(2.0, 1.0, 0.5),
        ambient: Ambient::Flat(v(0.2)),
        ..LinearLight::DEFAULT
    };
    // 0.5 × (0.2 + sun).
    let c = shade_linear(&floor(v(0.5)), &scene(&l, &[]), 1.0);
    near(c, Vec3::new(1.1, 0.6, 0.35), 1e-5);
    // The sun 60° off the normal: half of it.
    let mut s = scene(&l, &[]);
    s.sun_dir = Vec3::new(0.866_025_4, -0.5, 0.0);
    near(
        shade_linear(&floor(v(0.5)), &s, 1.0),
        Vec3::new(0.6, 0.35, 0.225),
        1e-4,
    );
    // From behind: the ambient alone.
    s.sun_dir = UP;
    near(shade_linear(&floor(v(0.5)), &s, 1.0), v(0.1), 1e-6);
}

#[test]
fn a_shadow_takes_the_suns_part_alone() {
    let l = LinearLight {
        sun: v(1.0),
        ambient: Ambient::Flat(v(0.25)),
        ..LinearLight::DEFAULT
    };
    // A white lamp 2 above, reach 4: (1 − 4/16)² = 0.5625.
    let lamp = [LocalLight::point(UP * 2.0, Color::WHITE, 4.0)];
    let s = LinearSurface {
        emissive: v(0.1),
        ..floor(v(0.8))
    };
    let lit = shade_linear(&s, &scene(&l, &lamp), 1.0);
    let half = shade_linear(&s, &scene(&l, &lamp), 0.5);
    let dark = shade_linear(&s, &scene(&l, &lamp), 0.0);
    near(dark, v(0.8 * (0.25 + 0.5625) + 0.1), 1e-5);
    near(half - dark, v(0.4), 1e-5);
    near(lit - dark, v(0.8), 1e-5);
}

#[test]
fn the_diffuse_share_spares_emissive() {
    let l = LinearLight {
        sun: v(1.0),
        diffuse: 0.96,
        ..LinearLight::DEFAULT
    };
    let s = LinearSurface {
        emissive: v(4.0),
        ..floor(v(0.5))
    };
    near(shade_linear(&s, &scene(&l, &[]), 1.0), v(4.48), 1e-5);
}

#[test]
fn inverse_square_gives_its_intensity_at_one_unit_and_zero_at_the_radius() {
    let f = LocalFalloff::InverseSquare;
    // Reach 10: at 1, (1 − 1e-4)²; at 5, (1 − 1/16)² / 25; at 10, nothing.
    assert!((f.distance(1.0, 10.0) - 0.9998).abs() < 1e-5);
    assert!((f.distance(25.0, 10.0) - 0.878_906_25 / 25.0).abs() < 1e-6);
    assert_eq!(f.distance(100.0, 10.0), 0.0);
    assert_eq!(f.distance(400.0, 10.0), 0.0);
    // It stops growing a centimeter away.
    assert_eq!(f.distance(1e-9, 10.0), f.distance(1e-8, 10.0));
    assert!((f.distance(1e-9, 10.0) - 1e4).abs() < 1.0);
    // The smooth curve is the light's own.
    let l = LocalLight::point(Vec3::ZERO, Color::WHITE, 2.0);
    for d2 in [0.0, 0.5, 1.0, 3.9, 4.0] {
        assert_eq!(LocalFalloff::Smooth.distance(d2, 2.0), l.falloff(d2));
    }
    // Half way between the cosines: 1/2 smooth, 1/4 squared.
    assert!((ConeFade::Falloff.at(0.5, LocalFalloff::Smooth) - 0.5).abs() < 1e-6);
    assert!((ConeFade::Falloff.at(0.5, f) - 0.25).abs() < 1e-6);
}

#[test]
fn a_spot_lights_its_cone() {
    let l = LinearLight {
        sun: Vec3::ZERO,
        falloff: LocalFalloff::InverseSquare,
        ..LinearLight::DEFAULT
    };
    let spot =
        |dir| [LocalLight::spot(UP * 2.0, dir, 0.3, 0.6, Color::WHITE, 20.0).with_intensity(8.0)];
    // On the axis: 8 / 4 × (1 − (2/20)⁴)².
    let c = shade_linear(&floor(v(1.0)), &scene(&l, &spot(DOWN)), 1.0);
    near(c, v(2.0 * 0.9999 * 0.9999), 1e-4);
    let c = shade_linear(&floor(v(1.0)), &scene(&l, &spot(SIDE)), 1.0);
    assert_eq!(c, Vec3::ZERO);
}

#[test]
fn three_colors_read_by_the_normals_height() {
    let a = Ambient::Trilight {
        sky: RED,
        equator: GREEN,
        ground: BLUE,
    };
    near(a.eval(UP), RED, 1e-6);
    near(a.eval(SIDE), GREEN, 1e-6);
    near(a.eval(DOWN), BLUE, 1e-6);
    near(
        a.eval(Vec3::new(0.8, 0.6, 0.0)),
        Vec3::new(0.6, 0.4, 0.0),
        1e-6,
    );
}

#[test]
fn harmonics_of_an_even_light_are_that_light() {
    let sh = AmbientSh::from_radiance(64, &|_| Vec3::new(0.3, 0.6, 0.9));
    for n in [UP, DOWN, SIDE, Vec3::new(0.6, 0.0, -0.8)] {
        near(sh.eval(n), Vec3::new(0.3, 0.6, 0.9), 2e-3);
    }
}

#[test]
fn harmonics_of_a_direction_follow_the_cosine_lobe() {
    // One light over a whole-sphere share of 1: 1 + 2c + 5/4·P₂(c) of it,
    // whatever the axis (the basis is not favored along y).
    for d in [
        UP,
        SIDE,
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.48, 0.6, 0.64),
    ] {
        let mut sh = AmbientSh::BLACK;
        sh.add(d, v(0.4), 1.0);
        for n in [d, UP, SIDE, Vec3::new(-0.6, 0.0, 0.8), d * -1.0] {
            let c = n.dot(d);
            let want = 0.4 * (1.0 + 2.0 * c + 1.25 * (1.5 * c * c - 0.5));
            near(sh.eval(n), v(want.max(0.0)), 1e-5);
        }
    }
}

#[test]
fn the_three_color_projection_is_the_integral() {
    let (sky, eq, ground) = (RED, GREEN, BLUE);
    let sh = AmbientSh::from_trilight(sky, eq, ground);
    let sampled = AmbientSh::from_radiance(64, &|d| {
        Ambient::Trilight {
            sky,
            equator: eq,
            ground,
        }
        .eval(d)
    });
    for n in [UP, SIDE, DOWN, Vec3::new(0.0, 0.6, 0.8)] {
        near(sh.eval(n), sampled.eval(n), 3e-3);
    }
    // Straight up: 1/4 + 1/3 + 5/64 of the sky, 1/2 − 5/32 of the equator,
    // 1/4 − 1/3 + 5/64 of the ground (below zero by a hair: clamped).
    near(sh.eval(UP), Vec3::new(0.661_458, 0.343_75, 0.0), 1e-4);
}

#[test]
fn a_lights_own_colors_start_a_linear_one() {
    let light = Light {
        ambient: 0.4,
        color: Color::WHITE,
        ambient_color: Color::rgb(188, 188, 188),
        ground: None,
        ..Light::DEFAULT
    };
    let l = LinearLight::from_light(&light);
    near(l.sun, v(0.6), 1e-6);
    // sRGB 188 is about half of white's light.
    near(l.ambient.eval(SIDE), v(0.4 * 0.502_886), 1e-4);
}

#[test]
fn fog_mixes_light_not_codes() {
    let fog = Fog {
        color: Color::WHITE,
        near: 10.0,
        far: 20.0,
    };
    near(fog_linear(Vec3::ZERO, &fog, 15.0), v(0.5), 1e-6);
    // Half of white's light shows as 188, not 128.
    assert_eq!(display(v(0.5)), Color::rgb(188, 188, 188));
    near(fog_linear(v(0.3), &Fog::NONE, 15.0), v(0.3), 0.0);
    assert_eq!(
        display(linear(Color::rgb(3, 77, 201))),
        Color::rgb(3, 77, 201)
    );
}

/// A caster over half of the map: lit, shaded and the filter's ramp.
#[test]
fn the_lookup_filters_the_edge_and_fades_with_distance() {
    let cam = Camera3 {
        eye: Vec3::new(0.0, 3.0, -6.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let fit = map_fit(&cam, 1.0, DOWN, 20.0, 1024, &[]).unwrap();
    let look = ShadowLookup::new(&fit, 1024, 0, 3, 20.0);
    // Everything left of map column 512 is covered by something near the
    // light.
    let half = |x: i32, _: i32| if x < 512 { 0.0 } else { 1.0 };
    let at = |mx: f32, z: f32, strength: f32| {
        // The world point under map x = mx (the fit's rows are orthogonal).
        let r = fit.matrix.m[0];
        let row = Vec3::new(r[0], r[1], r[2]);
        let p = row * ((mx - r[3]) / row.dot(row));
        look.visibility(p, UP, UP, z, strength, &half)
    };
    let texel = 2.0 / 1024.0;
    assert_eq!(at(0.5, 5.0, 1.0), 1.0);
    assert_eq!(at(-0.5, 5.0, 1.0), 0.0);
    assert!((at(-0.5, 5.0, 0.7) - 0.3).abs() < 1e-6, "strength");
    // On the edge between two columns: half; a texel off, 1/3 more.
    assert!((at(0.0, 5.0, 1.0) - 0.5).abs() < 0.02);
    assert!((at(texel, 5.0, 1.0) - 5.0 / 6.0).abs() < 0.02);
    // The last fifth of the distance fades it out.
    assert!((at(-0.5, 18.0, 1.0) - 0.5).abs() < 1e-5);
    assert_eq!(at(-0.5, 20.0, 1.0), 1.0);
    // Turned away from the sun: the diffuse term is already 0.
    assert_eq!(look.visibility(Vec3::ZERO, DOWN, UP, 5.0, 1.0, &half), 1.0);
}

/// Under a normal bias a point asks the map where it is: a plane alone in it,
/// drawn as the light pass draws it, never finds itself, whatever the filter
/// and the slope, and still finds what stands before it.
#[test]
fn a_slope_gains_the_depth_its_filter_reaches() {
    let cam = Camera3 {
        eye: Vec3::new(0.0, 2.0, -5.0),
        ..Camera3::DEFAULT
    };
    const SIZE: u32 = 1024;
    let sun = Vec3::new(0.3, -0.8, 0.5);
    let sun = sun * (1.0 / sun.dot(sun).sqrt());
    let fit = map_fit(&cam, 1.0, sun, 20.0, SIZE as u16, &[]).unwrap();
    let row = |i: usize| {
        let r = fit.matrix.m[i];
        Vec3::new(r[0], r[1], r[2])
    };
    // The map's axes in the world, its rows without their scale.
    let (x, y) = (row(0) * fit.radius, row(1) * fit.radius);
    let to_light = sun * -1.0;
    let mut without = 0;
    for tilt in [0.0f32, 45.0, 60.0, 75.0] {
        for turn in [0.0f32, 27.0, 45.0, 200.0] {
            let ((ts, tc), (s, c)) = (turn.to_radians().sin_cos(), tilt.to_radians().sin_cos());
            let n = to_light * c + (x * tc + y * ts) * s;
            // The plane's depth in the middle of a texel, and the bias of
            // the light pass: 1.5 times what the depth gains by a texel.
            let origin = fit.matrix.transform_point(Vec3::ZERO);
            let per = |a: Vec3| n.dot(a) / n.dot(to_light) * fit.texel / fit.depth;
            let (dx, dy) = (per(x), per(y));
            let plane = |i: i32, j: i32, front: f32| {
                let at = |k: i32| k as f32 + 0.5 - SIZE as f32 / 2.0;
                let half = SIZE as f32 / 2.0;
                let (u, v) = (at(i) - origin.x * half, at(j) + origin.y * half);
                origin.z + dx * u - dy * v + 1.5 * dx.abs().max(dy.abs()) - front
            };
            for taps in [2, 3, 4] {
                for softness in [0, 160, 255] {
                    let whole = ShadowLookup::new(&fit, SIZE, softness, taps, 20.0);
                    let look = ShadowLookup {
                        offset: 0.0,
                        across: fit.across(),
                        ..whole
                    };
                    let bare = ShadowLookup {
                        across: 0.0,
                        ..look
                    };
                    let see = |l: &ShadowLookup, front: f32| {
                        l.visibility(Vec3::ZERO, n, to_light, 5.0, 1.0, &|i, j| {
                            plane(i, j, front)
                        })
                    };
                    let name = format!("{tilt} turned {turn}, {taps} taps, softness {softness}");
                    assert_eq!(see(&look, 0.0), 1.0, "{name}");
                    let blocker = 1.5 * fit.texel / fit.depth
                        + 2.0 * (dx.abs() + dy.abs()) * (taps as f32 * 2.5 + 2.0);
                    assert_eq!(see(&look, blocker), 0.0, "{name}: a caster in front");
                    without += u32::from(see(&bare, 0.0) < 1.0);
                }
            }
        }
    }
    assert!(
        without > 20,
        "the slope alone would shadow itself: {without}"
    );
}

/// A mesh without normals takes the ambient's average alone: no sun, no
/// lamp, no wet darkening.
#[test]
fn a_zero_normal_takes_the_mean_ambient() {
    let tri = Ambient::Trilight {
        sky: BLUE,
        equator: v(0.4),
        ground: RED,
    };
    // Over the sphere, max(y, 0) averages 1/4.
    near(tri.mean(), Vec3::new(0.45, 0.2, 0.45), 1e-6);
    near(Ambient::Flat(RED).mean(), RED, 0.0);
    // The mean is what `eval` averages to.
    let probe = Ambient::Sh(AmbientSh::from_radiance(12, &|d| {
        v(1.0 + 0.3 * d.y + 0.2 * d.x)
    }));
    for a in [tri, probe] {
        let mean = AmbientSh::from_radiance(24, &|d| a.eval(d)).c[0];
        near(a.mean(), mean, 1e-3);
    }
    let l = LinearLight {
        sun: v(3.0),
        ambient: tri,
        diffuse: 0.5,
        ..LinearLight::DEFAULT
    };
    let lamp = [LocalLight::point(UP, Color::WHITE, 5.0)];
    let s = LinearSurface {
        normal: Vec3::ZERO,
        gloss: 1.0,
        emissive: v(0.1),
        ..floor(v(0.8))
    };
    let mut sc = scene(&l, &lamp);
    sc.wetness = 1.0;
    let c = shade_linear(&s, &sc, 1.0);
    near(c, tri.mean() * 0.4 + v(0.1), 1e-6);
}

/// A lamp never takes light away, and one bad number is a dark term, not a
/// black picture.
#[test]
fn bad_numbers_are_dark_terms() {
    let l = LinearLight {
        ambient: Ambient::Flat(v(0.2)),
        ..LinearLight::DEFAULT
    };
    let lamp = LocalLight::point(UP, Color::WHITE, 5.0);
    let bare = shade_linear(&floor(v(0.5)), &scene(&l, &[]), 1.0);
    for bad in [-2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let lamps = [lamp.with_intensity(bad)];
        assert_eq!(
            shade_linear(&floor(v(0.5)), &scene(&l, &lamps), 1.0),
            bare,
            "{bad}"
        );
    }
    let broken = LinearLight {
        sun: Vec3::new(f32::NAN, 1.0, f32::INFINITY),
        ambient: Ambient::Trilight {
            sky: Vec3::new(1.0, f32::NAN, 0.0),
            equator: v(0.2),
            ground: v(f32::NAN),
        },
        diffuse: f32::NAN,
        ..LinearLight::DEFAULT
    };
    let l = broken.finite();
    assert_eq!((l.sun, l.diffuse), (GREEN, 0.0));
    assert_eq!(
        l.ambient,
        Ambient::Trilight {
            sky: RED,
            equator: v(0.2),
            ground: Vec3::ZERO,
        }
    );
    assert_eq!(LinearLight::DEFAULT.finite(), LinearLight::DEFAULT);
}

/// The strength multiplies the emissive as it is stored, and the product is
/// decoded: `((s + 0.055) / 1.055)^2.4` for white, by hand.
#[test]
fn an_emission_is_decoded_after_its_strength() {
    for (strength, light) in [(0.0, 0.0), (1.0, 1.0), (2.0, 4.954), (4.0, 25.29)] {
        let e = emission(Color::WHITE, EmissiveStrength::new(strength));
        near(e, v(light), light * 0.002);
    }
    // At strength 1 it is the color, to the bit.
    let c = Color::rgb(200, 100, 3);
    assert_eq!(emission(c, EmissiveStrength::ONE), linear(c));
}
