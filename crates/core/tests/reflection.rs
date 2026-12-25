//! What the linear tier's surfaces mirror (`trino_core::reflection`, issue
//! #237, ADR 0069), against numbers worked out by hand and against the
//! microfacet integral itself.

use trino_core::lit::{
    Ambient, AmbientSh, BRIGHTEST_HIGHLIGHT, LinearLight, LinearScene, LinearSurface, Reflection,
    metal_highlight, shade_linear,
};
use trino_core::post::encode;
use trino_core::reflection::{BRIGHTEST, Lobe, grazing_share, head_on};
use trino_core::{Color, LocalLight, Vec3};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// Red above, green across, blue below: a color says where it came from.
const SKY: Reflection = Reflection {
    sky: Vec3::new(1.0, 0.0, 0.0),
    horizon: Vec3::new(0.0, 1.0, 0.0),
    ground: Vec3::new(0.0, 0.0, 1.0),
    strength: 1.0,
    grazing: 0.0,
};

#[track_caller]
fn near(a: Vec3, b: Vec3, eps: f32) {
    let d = a - b;
    let worst = d.x.abs().max(d.y.abs()).max(d.z.abs());
    assert!(worst <= eps, "{a:?} vs {b:?} ({worst})");
}

fn v(x: f32) -> Vec3 {
    Vec3::new(x, x, x)
}

/// In the shade: the ambient and the surroundings alone.
fn shade(s: &LinearSurface, linear: &LinearLight, eye: Vec3) -> Vec3 {
    let scene = LinearScene {
        linear,
        sun_dir: Vec3::new(0.0, -1.0, 0.0),
        locals: &[],
        wetness: 0.0,
        eye,
    };
    shade_linear(s, &scene, 0.0)
}

fn surface(normal: Vec3, albedo: Vec3, gloss: f32, metal: f32) -> LinearSurface {
    LinearSurface {
        pos: Vec3::ZERO,
        normal,
        albedo,
        emissive: Vec3::ZERO,
        gloss,
        metal,
    }
}

fn lit_by(reflection: Reflection) -> LinearLight {
    LinearLight {
        ambient: Ambient::Flat(v(0.3)),
        reflection,
        ..LinearLight::DEFAULT
    }
}

/// A polished white metal is a mirror: the color at the mirrored height, all
/// of it, and none of the ambient.
#[test]
fn a_polished_metal_shows_the_sky_it_faces() {
    let l = lit_by(SKY);
    // The eye level with the surface, normals tilted by t: the mirrored
    // height is sin 2t. For the 3-4-5 normals, 2 · 0.6 · 0.8 = 0.96.
    for (n, want) in [
        (Vec3::new(0.0, 0.6, -0.8), Vec3::new(0.96, 0.04, 0.0)),
        (Vec3::new(0.0, -0.6, -0.8), Vec3::new(0.0, 0.04, 0.96)),
        (Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 1.0, 0.0)),
    ] {
        let eye = Vec3::new(0.0, 0.0, -9.0);
        near(shade(&surface(n, v(1.0), 1.0, 1.0), &l, eye), want, 1e-4);
        // A gold one mirrors it in its own color, but for the edge's share:
        // Schlick's (1 − n·v)⁵ is 0.2⁵ = 0.00032 at a cosine of 0.8.
        let gold = Vec3::new(1.0, 0.5, 0.25);
        let c = shade(&surface(n, gold, 1.0, 1.0), &l, eye);
        near(c, Vec3::new(want.x, want.y * 0.5, want.z * 0.25), 0.0075);
    }
}

/// The rougher, the less it gathers and the more of the sky it blurs. The
/// numbers at a gloss of 0 are the integral's: 0.307 of the light head-on,
/// from around the normal at 0.629 of its height.
#[test]
fn a_rough_metal_blurs_and_darkens_it() {
    let l = lit_by(SKY);
    let up = |gloss| shade(&surface(UP, v(1.0), gloss, 1.0), &l, UP * 5.0);
    near(up(1.0), Vec3::new(1.0, 0.0, 0.0), 1e-4);
    // Looking down on it: the horizon's share is what the sky's lacks.
    let rough = up(0.0);
    near(rough, Vec3::new(0.307 * 0.63, 0.307 * 0.37, 0.0), 0.02);
    let half = up(0.5);
    assert!(rough.x < half.x && half.x < 1.0, "{half:?}");
    assert!(half.y > 0.05 && half.y < half.x, "{half:?}");
}

/// Anything but a metal mirrors 4 % head-on, whatever its color, and nearly
/// all at the edge: on top of its ambient.
#[test]
fn the_rest_mirror_at_grazing_angles() {
    let white = Reflection {
        sky: v(1.0),
        horizon: v(1.0),
        ground: v(1.0),
        strength: 1.0,
        grazing: 0.0,
    };
    let l = lit_by(white);
    let bare = lit_by(Reflection::OFF);
    let n = Vec3::new(0.0, 0.0, -1.0);
    let gain = |cos: f32, gloss, albedo| {
        let eye = Vec3::new((1.0 - cos * cos).sqrt(), 0.0, -cos) * 7.0;
        let s = surface(n, albedo, gloss, 0.0);
        shade(&s, &l, eye) - shade(&s, &bare, eye)
    };
    for albedo in [Vec3::ZERO, v(0.8), Vec3::new(0.9, 0.1, 0.0)] {
        near(gain(1.0, 1.0, albedo), v(0.04), 1e-3);
        near(gain(1.0, 0.0, albedo), v(0.0123), 2e-3);
        // Schlick at 60°: 0.04 + 0.96 / 32 = 0.07; at a cosine of 0.1,
        // 0.04 + 0.96 · 0.59049 = 0.607.
        near(gain(0.5, 1.0, albedo), v(0.07), 0.01);
        near(gain(0.1, 1.0, albedo), v(0.607), 0.035);
    }
    // A matte one has little edge to show.
    assert!(gain(0.1, 0.0, v(0.8)).x < 0.06);
}

/// Off by default and at a strength of 0, to the bit, whatever the colors.
#[test]
fn a_strength_of_zero_is_the_light_without_it() {
    assert_eq!(LinearLight::DEFAULT.reflection, Reflection::OFF);
    assert_eq!(
        LinearLight::from_light(&trino_core::DEFAULT_LIGHT).reflection,
        Reflection::OFF
    );
    let eye = Vec3::new(1.0, 2.0, -3.0);
    for strength in [0.0, -1.0, f32::NAN] {
        let off = Reflection { strength, ..SKY };
        assert_eq!(off.finite(), Reflection::OFF);
        for metal in [0.0, 0.7, 1.0] {
            let s = surface(Vec3::new(0.0, 0.6, -0.8), v(0.5), 0.6, metal);
            // 0.5 of the ambient's 0.3.
            assert_eq!(shade(&s, &lit_by(off.finite()), eye), v(0.15));
            assert_eq!(
                shade(
                    &s,
                    &lit_by(Reflection {
                        strength: 0.0,
                        ..SKY
                    }),
                    eye
                ),
                v(0.15)
            );
        }
    }
}

/// Numbers whose product leaves `f32` stay bright, and none is touched
/// below [`BRIGHTEST`].
#[test]
fn a_color_times_its_strength_never_overflows() {
    let all = |c: f32, strength| Reflection {
        sky: v(c),
        horizon: v(c),
        ground: v(c),
        strength,
        grazing: 0.0,
    };
    let eye = Vec3::new(0.0, 0.0, -9.0);
    let metal = surface(Vec3::new(0.0, 0.6, -0.8), v(1.0), 0.8, 1.0);
    for (c, strength) in [
        (100.0, 1e38),
        (3e38, 2.0),
        (0.5, f32::MAX),
        (f32::MAX, f32::MAX),
        (f32::MAX, 1.0),
    ] {
        let r = all(c, strength).finite();
        assert!(
            (r.sky.x * r.strength / BRIGHTEST - 1.0).abs() < 1e-5,
            "{r:?}"
        );
        let light = shade(&metal, &lit_by(r), eye).x;
        assert!(
            light > 1000.0 && light < 65504.0,
            "{c} x {strength}: {light}"
        );
    }
    // Opposite colors under a tiny strength: their difference is a number.
    let r = Reflection {
        ground: v(-f32::MAX),
        ..all(f32::MAX, 1e-30)
    }
    .finite();
    assert!(shade(&metal, &lit_by(r), eye).x.is_finite());
    for r in [SKY, all(-3.0, 0.5), all(BRIGHTEST, 1.0), all(16.0, 2048.0)] {
        assert_eq!(r.finite(), r);
    }
}

/// What ADR 0069 §5 says of the energy: everything white under white
/// surroundings. A metal gives back what it gets; anything else gives its
/// whole diffuse and the reflection on top, unless `diffuse` leaves room.
#[test]
fn how_much_light_a_white_surface_gives_back() {
    let white = Reflection {
        sky: v(1.0),
        horizon: v(1.0),
        ground: v(1.0),
        strength: 1.0,
        grazing: 0.0,
    };
    let back = |nv: f32, gloss: f32, metal: f32, diffuse: f32| {
        let linear = LinearLight {
            ambient: Ambient::Flat(v(1.0)),
            diffuse,
            ..lit_by(white)
        };
        let eye = Vec3::new((1.0 - nv * nv).sqrt(), nv, 0.0) * 8.0;
        shade(&surface(UP, v(1.0), gloss, metal), &linear, eye).x
    };
    let mut most = 0.0f32;
    for i in 0..=100 {
        for j in 0..=100 {
            most = most.max(back(i as f32 / 100.0, j as f32 / 100.0, 1.0, 1.0));
        }
    }
    assert!((1.0..1.0185).contains(&most), "a metal: {most}");
    for (nv, diffuse, want) in [(1.0, 1.0, 1.04), (0.1, 1.0, 1.64), (1.0, 0.96, 1.0)] {
        let got = back(nv, 1.0, 0.0, diffuse);
        assert!((got - want).abs() < 0.01, "{nv}, {diffuse}: {got}");
    }
}

/// The strength scales what is mirrored and, up to 1, trades a metal's
/// ambient for it, so nothing jumps where it leaves 0.
#[test]
fn the_strength_trades_a_metals_ambient_for_its_reflection() {
    let n = Vec3::new(0.0, 0.6, -0.8);
    let eye = Vec3::new(0.0, 0.0, -9.0);
    let s = surface(n, v(1.0), 1.0, 1.0);
    let at = |strength| shade(&s, &lit_by(Reflection { strength, ..SKY }), eye);
    let sky = Vec3::new(0.96, 0.04, 0.0);
    near(at(1e-4), v(0.3), 1e-3);
    near(at(0.5), v(0.15) + sky * 0.5, 1e-4);
    near(at(1.0), sky, 1e-4);
    near(at(2.0), sky * 2.0, 1e-4);
    // Half a metal keeps half of it.
    let half = surface(n, v(1.0), 1.0, 0.5);
    let c = shade(&half, &lit_by(SKY), eye);
    near(c, v(0.15) + sky * 0.52, 1e-3);
}

/// The sun's shadow takes none of it, a wet floor mirrors as if polished,
/// and a mesh without normals mirrors nothing.
#[test]
fn what_else_changes_a_reflection() {
    let l = lit_by(SKY);
    let eye = Vec3::new(0.0, 1.0, -6.0);
    let s = surface(UP, v(0.5), 0.0, 0.0);
    let lamp = [LocalLight::point(UP * 2.0, Color::WHITE, 4.0)];
    let mut scene = LinearScene {
        linear: &l,
        sun_dir: UP * -1.0,
        locals: &lamp,
        wetness: 0.0,
        eye,
    };
    let bare = LinearLight {
        reflection: Reflection::OFF,
        ..l
    };
    let gain = |scene: &LinearScene, visible| {
        let off = LinearScene {
            linear: &bare,
            ..*scene
        };
        shade_linear(&s, scene, visible) - shade_linear(&s, &off, visible)
    };
    near(gain(&scene, 1.0), gain(&scene, 0.0), 1e-6);
    let dry = gain(&scene, 0.0);
    scene.wetness = 1.0;
    let wet = gain(&scene, 0.0);
    assert!(wet.y > dry.y * 4.0, "{wet:?} vs {dry:?}");
    let blank = surface(Vec3::ZERO, v(0.5), 1.0, 1.0);
    near(shade(&blank, &l, eye), v(0.15), 1e-6);
}

#[test]
fn the_ambients_colors_make_a_start() {
    let r = Reflection::from_ambient(&Ambient::Trilight {
        sky: SKY.sky,
        equator: SKY.horizon,
        ground: SKY.ground,
    });
    assert_eq!(r, SKY);
    let flat = Reflection::from_ambient(&Ambient::Flat(v(0.2)));
    assert_eq!(
        (flat.sky, flat.horizon, flat.ground),
        (v(0.2), v(0.2), v(0.2))
    );
    // Harmonics that lean along x: the horizon is the average around it.
    let sh = AmbientSh::from_radiance(16, &|d| v(1.0 + 0.5 * d.x));
    near(
        Reflection::from_ambient(&Ambient::Sh(sh)).horizon,
        v(1.0),
        5e-3,
    );
}

/// The reflected share of light arriving from everywhere, its mean
/// direction and the mean of `|direction · up|`, from the model itself: the
/// glTF 2.0 specification's GGX distribution, separable Smith masking and
/// Schlick Fresnel, sampled by the distribution (Karis 2013, equation 8's
/// estimator).
struct Truth {
    whole: f64,
    mean: [f64; 3],
    wide: Vec<f64>,
}

fn integrate(nv: f64, gloss: f64, f0: f64, ups: &[[f64; 3]]) -> Truth {
    let a2 = (1.0 - gloss).powi(4);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // The normal is z, the eye in the xz plane.
    let eye = [(1.0 - nv * nv).sqrt(), 0.0, nv];
    let g1 = |c: f64| 2.0 * c / (c + (a2 + (1.0 - a2) * c * c).sqrt());
    let (rings, turns) = (256, 128);
    let mut t = Truth {
        whole: 0.0,
        mean: [0.0; 3],
        wide: vec![0.0; ups.len()],
    };
    for i in 0..rings {
        let u = (i as f64 + 0.5) / rings as f64;
        let nh = ((1.0 - u) / (1.0 + (a2 - 1.0) * u)).sqrt();
        let across = (1.0 - nh * nh).sqrt();
        for j in 0..turns {
            let p = core::f64::consts::TAU * (j as f64 + 0.5) / turns as f64;
            let h = [across * p.cos(), across * p.sin(), nh];
            let vh = dot(eye, h);
            let l: [f64; 3] = core::array::from_fn(|k| 2.0 * vh * h[k] - eye[k]);
            if vh <= 0.0 || l[2] <= 0.0 {
                continue;
            }
            let fresnel = f0 + (1.0 - f0) * (1.0 - vh).powi(5);
            let w = g1(l[2]) * g1(nv) * vh / (nh * nv) * fresnel / (rings * turns) as f64;
            t.whole += w;
            for (m, l) in t.mean.iter_mut().zip(l) {
                *m += w * l;
            }
            for (m, up) in t.wide.iter_mut().zip(ups) {
                *m += w * dot(l, *up).abs();
            }
        }
    }
    t
}

/// The fits against the integral they stand for, over a pale horizon (1)
/// between a darker sky (0.4) and a dark ground (0.1), every angle and every way up. The
/// bounds are what ADR 0069 states.
#[test]
fn the_formulas_hold_to_the_microfacet_integral() {
    let ups: Vec<[f64; 3]> = (0..24)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f64 + 0.5) / 24.0;
            let a = 2.399_963 * i as f64;
            let q = (1.0 - y * y).sqrt();
            [q * a.cos(), y, q * a.sin()]
        })
        .collect();
    for (f0, mean_max, worst_max) in [(1.0, 0.01, 0.08), (0.04, 0.002, 0.06)] {
        let (mut sum, mut weight, mut worst) = (0.0, 0.0, 0.0f64);
        for i in 0..12 {
            let nv = (i as f64 + 1.0) / 12.0;
            for g in 0..=8 {
                // At a gloss of 1 the distribution is a point: nearly it.
                let gloss = (g as f64 / 8.0).min(0.98);
                let t = integrate(nv, gloss, f0, &ups);
                for (k, up) in ups.iter().enumerate() {
                    let y = t.mean[0] * up[0] + t.mean[1] * up[1] + t.mean[2] * up[2];
                    // 0.4 × max(y, 0) + 0.1 × max(−y, 0) + (1 − |y|).
                    let (above, below) = ((t.wide[k] + y) * 0.5, (t.wide[k] - y) * 0.5);
                    let want = above * 0.4 + below * 0.1 + t.whole - t.wide[k];
                    let r = Reflection {
                        sky: v(0.4),
                        horizon: v(1.0),
                        ground: v(0.1),
                        strength: 1.0,
                        grazing: 0.0,
                    };
                    // Turned so that `up` is y: its height over the normal
                    // (z) and the eye are all that counts.
                    let (n, eye) = facing(up, nv);
                    let got = r.mirrored(n, eye, gloss as f32, v(f0 as f32), 0.0).x as f64;
                    let e = (got - want).abs();
                    worst = worst.max(e);
                    // A sphere's picture has an area of nv under each angle.
                    sum += e * nv;
                    weight += nv;
                }
            }
        }
        let mean = sum / weight;
        println!("f0 {f0}: mean {mean:.4}, worst {worst:.4}");
        assert!(mean <= mean_max && worst <= worst_max, "{mean} {worst}");
    }
}

/// The normal and the eye of [`integrate`]'s frame seen where `up` is y.
fn facing(up: &[f64; 3], nv: f64) -> (Vec3, Vec3) {
    // Any two directions across `up` complete the frame.
    let u = Vec3::new(up[0] as f32, up[1] as f32, up[2] as f32);
    let side = if u.x.abs() < 0.5 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    let a = u.cross(side).normalized();
    let b = u.cross(a);
    let turn = |d: Vec3| Vec3::new(d.dot(a), d.dot(u), d.dot(b));
    let across = (1.0 - nv * nv).sqrt() as f32;
    (
        turn(Vec3::new(0.0, 0.0, 1.0)),
        turn(Vec3::new(across, 0.0, nv as f32)),
    )
}

/// What a lobe is at the ends: a mirror when polished, the normal's own
/// hemisphere when rough, and never more light than arrives.
#[test]
fn a_lobe_keeps_to_its_bounds() {
    for i in 0..=20 {
        let nv = i as f32 / 20.0;
        let m = Lobe::new(nv, 1.0);
        assert_eq!((m.along_normal, m.along_mirror), (0.0, 1.0));
        assert_eq!((m.width, m.steep), (0.0, 1.0));
        assert!((m.scale + m.bias - 1.0).abs() < 1e-6);
        // Schlick's own curve, within the fit.
        assert!((m.bias - (1.0 - nv).powi(5)).abs() < 0.035, "{nv}");
        for g in 0..=20 {
            let l = Lobe::new(nv, g as f32 / 20.0);
            assert!(l.scale >= 0.0 && l.bias >= 0.0, "{nv} {g}: {l:?}");
            assert!(l.scale + l.bias <= 1.02, "{nv} {g}: {l:?}");
        }
    }
    assert_eq!(Lobe::new(0.4, 0.0).along_mirror, 0.0);
    let gold = Vec3::new(1.0, 0.7, 0.3);
    assert_eq!(head_on(gold, 0.0), v(0.04));
    near(head_on(gold, 1.0), gold, 1e-6);
}

/// Issue #247's law, by hand: `(f0 + (edge − f0)(1 − n·v)⁴) / (1 + α²)`.
#[test]
fn the_grazing_share_is_the_measured_law() {
    let near = |got: f32, want: f32| assert!((got - want).abs() < 1e-6, "{got}, not {want}");
    // No metal, gloss 0.5: the edge closes on 0.04 + 0.5; at a cosine of 0.5
    // it is 0.04 + 0.5/16 = 0.07125, over 1 + 0.25² = 1.0625.
    near(grazing_share(0.04, 0.5, 0.5, 0.0), 0.07125 / 1.0625);
    near(grazing_share(0.04, 0.0, 0.5, 0.0), 0.54 / 1.0625);
    // Head-on nothing but the reflectance; polished, it closes on 1.
    near(grazing_share(0.04, 1.0, 1.0, 0.0), 0.04);
    near(grazing_share(0.04, 0.0, 1.0, 0.0), 1.0);
    // Half a metal: 0.5 + 1 − 0.48 stops at 1.
    near(grazing_share(0.3, 0.0, 0.5, 0.5), 1.0 / 1.0625);
    // Matte: what is no metal has no rim, and half the lobe is lost.
    near(grazing_share(0.04, 0.2, 0.0, 0.0), 0.02);
    near(grazing_share(1.0, 0.7, 0.0, 1.0), 0.5);

    // What `mirrored` makes of it under a light of 1 from everywhere, where
    // no direction counts; halfway is the mean of the two shares.
    let white = Reflection {
        sky: v(1.0),
        horizon: v(1.0),
        ground: v(1.0),
        strength: 1.0,
        grazing: 1.0,
    };
    let eye = Vec3::new(0.8, 0.6, 0.0);
    for (gloss, f0, metal) in [(0.12, 0.04, 0.0), (0.75, 0.04, 0.0), (0.45, 0.6, 0.6)] {
        let at = |grazing| {
            let r = Reflection { grazing, ..white };
            r.mirrored(UP, eye, gloss, v(f0), metal).x
        };
        near(at(1.0), grazing_share(f0, 0.6, gloss, metal));
        near(at(0.5), (at(0.0) + at(1.0)) * 0.5);
        let l = Lobe::new(0.6, gloss);
        near(at(0.0), f0 * l.scale + l.bias);
    }
}

/// The spheres of issue #247, no lights, under ADR 0069's plain sky: the
/// mean error in 1/255 of the display against the measured law times the sky
/// blurred by the GGX distribution around the mirrored eye. The gaps the
/// issue names close to about 1 for what is no metal.
#[test]
fn the_measured_law_closes_the_spheres() {
    let sky = Reflection {
        sky: Vec3::new(0.35, 0.55, 1.0),
        horizon: Vec3::new(0.75, 0.8, 0.85),
        ground: Vec3::new(0.12, 0.1, 0.08),
        strength: 1.0,
        grazing: 0.0,
    };
    for (gloss, albedo, metal, before, after) in [
        (0.12, 0.05, 0.0, 3.7, 1.0),
        (0.5, 0.05, 0.0, 4.5, 1.1),
        (0.75, 0.05, 0.0, 3.2, 0.6),
        (0.45, 0.5, 0.5, 7.7, 2.0),
        (0.45, 0.75, 0.8, 7.7, 3.0),
    ] {
        let blurred = Blurred::new(&sky, gloss);
        let f0 = head_on(v(albedo), metal);
        let ambient = v(albedo * 0.96 * (1.0 - metal) * 0.3);
        let error = |grazing: f32| {
            let r = Reflection { grazing, ..sky };
            let (mut sum, mut n) = (0.0, 0);
            for tilt in [-0.1f32, 0.13, 0.4] {
                let eye = Vec3::new(0.0, tilt.sin(), tilt.cos());
                let up = Vec3::new(0.0, tilt.cos(), -tilt.sin());
                for i in -9..=9 {
                    for j in -9..=9 {
                        let (x, y) = (i as f32 / 9.5, j as f32 / 9.5);
                        if x * x + y * y >= 0.99 {
                            continue;
                        }
                        let z = (1.0 - x * x - y * y).sqrt();
                        let normal = Vec3::new(x, 0.0, 0.0) + up * y + eye * z;
                        // The law, spelled out: not the engine's function.
                        let edge = (gloss + 1.0 - 0.96 * (1.0 - metal)).min(1.0);
                        let share = f0.x + (edge - f0.x) * (1.0 - z).powi(4);
                        let want = blurred.at(2.0 * z * normal.y - eye.y) * share;
                        let got = r.mirrored(normal, eye, gloss, f0, metal);
                        let [a, b] = [want + ambient, got + ambient]
                            .map(|c| [c.x, c.y, c.z].map(|c| encode(c.min(1.0)) * 255.0));
                        for (a, b) in a.iter().zip(b) {
                            sum += (a - b).abs();
                            n += 1;
                        }
                    }
                }
            }
            sum / n as f32
        };
        let (was, is) = (error(0.0), error(1.0));
        println!("gloss {gloss}, albedo {albedo}, metal {metal}: {was:.2} -> {is:.2}");
        assert!((was - before).abs() < 0.25, "{gloss}, {metal}: {was}");
        assert!(is < after + 0.15, "{gloss}, {metal}: {is}");
    }
}

/// A sky blurred by the GGX distribution of a gloss, the normal and the eye
/// both along the mirrored direction (Karis 2013), times the share of that
/// lobe that leaves the surface; by the direction's height.
struct Blurred(Vec<Vec3>);

impl Blurred {
    fn new(sky: &Reflection, gloss: f32) -> Blurred {
        let a = (1.0 - gloss) * (1.0 - gloss);
        let light = |y: f32| {
            sky.horizon
                + (sky.sky - sky.horizon) * y.max(0.0)
                + (sky.ground - sky.horizon) * (-y).max(0.0)
        };
        let at = |y: f32| {
            let across = (1.0 - y * y).max(0.0).sqrt();
            let (mut sum, mut weight, mut out) = (Vec3::ZERO, 0.0, 0);
            let (rings, turns) = (64, 32);
            for i in 0..rings {
                let u = (i as f32 + 0.5) / rings as f32;
                let c = ((1.0 - u) / (1.0 + (a * a - 1.0) * u)).sqrt();
                let nl = 2.0 * c * c - 1.0;
                if nl <= 0.0 {
                    continue;
                }
                out += 1;
                for j in 0..turns {
                    let p = core::f32::consts::TAU * (j as f32 + 0.5) / turns as f32;
                    let h = (1.0 - c * c).sqrt() * p.cos() * across + c * y;
                    sum += light(2.0 * c * h - y) * nl;
                    weight += nl;
                }
            }
            // The share is counted here, and is 1 / (1 + α²).
            let share = out as f32 / rings as f32;
            assert!(
                (share - 1.0 / (1.0 + a * a)).abs() < 0.01,
                "{gloss}: {share}"
            );
            sum * (1.0 / (weight * (1.0 + a * a)))
        };
        Blurred((0..=200).map(|i| at(i as f32 / 100.0 - 1.0)).collect())
    }

    fn at(&self, y: f32) -> Vec3 {
        let x = (y + 1.0).clamp(0.0, 2.0) * 100.0;
        let i = (x as usize).min(199);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f32)
    }
}

/// The metal's lobe, by hand: `D · V · (n·l)` with everything head-on is
/// `1/α² · 1/4`, and it holds to its cap where that is a point.
#[test]
fn a_metals_lobe_is_the_specifications() {
    let near = |got: f32, want: f32| assert!((got / want - 1.0).abs() < 1e-4, "{got}, not {want}");
    // Gloss 0.5: α 0.25. Matte: α 1, a quarter of the light. Gloss 0.8: α 0.04.
    near(metal_highlight(UP, UP, UP, 0.5), 4.0);
    near(metal_highlight(UP, UP, UP, 0.0), 0.25);
    near(metal_highlight(UP, UP, UP, 0.8), 156.25);
    // The light at 60 degrees, the eye head-on, gloss 0.5: n·h² is 0.75,
    // D = 0.0625 / (1 − 0.75·0.9375)² = 0.70914, and
    // V = 0.5 / (√(0.25·0.9375 + 0.0625) + 0.5·1) = 0.47853.
    let low = Vec3::new(0.75f32.sqrt(), 0.5, 0.0);
    near(metal_highlight(UP, low, UP, 0.5), 0.70914 * 0.47853 * 0.5);
    // Light and eye trade places but for the n·l.
    near(metal_highlight(UP, UP, low, 0.5), 0.70914 * 0.47853);
    for gloss in [0.95, 1.0] {
        assert_eq!(metal_highlight(UP, UP, UP, gloss), BRIGHTEST_HIGHLIGHT);
    }
    // Behind the surface there is none, and along it a number.
    assert_eq!(metal_highlight(UP, low * -1.0, UP, 0.5), 0.0);
    let flat = Vec3::new(1.0, 0.0, 0.0);
    for gloss in [0.0, 0.5, 1.0] {
        let k = metal_highlight(UP, low, flat, gloss);
        assert!((0.0..=BRIGHTEST_HIGHLIGHT).contains(&k), "{gloss}: {k}");
    }
}

/// The mean error, in 1/255 of the display, of a ball under a sun of 0.8
/// from three directions against the glTF specification's microfacet model
/// (appendix B): without `metal_shine`, then with it whole.
fn ball_errors(metal: f32, albedo: f32, gloss: f32) -> [f32; 2] {
    let eye = Vec3::new(0.0, 0.0, 1.0);
    let f0 = 0.04 + (albedo - 0.04) * metal;
    let a2 = (1.0 - gloss).powi(4);
    let suns = [(0.4, 0.6, 0.69), (0.0, 0.3, 0.95), (-0.8, 0.5, 0.3)];
    [0.0, 1.0].map(|metal_shine| {
        let linear = LinearLight {
            sun: v(0.8),
            ambient: Ambient::Flat(Vec3::ZERO),
            diffuse: 0.96,
            metal_shine,
            ..LinearLight::DEFAULT
        };
        let (mut sum, mut count) = (0.0, 0);
        for (x, y, z) in suns {
            let to_sun = Vec3::new(x, y, z).normalized();
            let h = (to_sun + eye).normalized();
            let scene = LinearScene {
                linear: &linear,
                sun_dir: to_sun * -1.0,
                locals: &[],
                wetness: 0.0,
                eye: eye * 1e4,
            };
            for i in -19..=19 {
                for j in -19..=19 {
                    let (x, y) = (i as f32 / 20.0, j as f32 / 20.0);
                    if x * x + y * y >= 0.98 {
                        continue;
                    }
                    let normal = Vec3::new(x, y, (1.0 - x * x - y * y).sqrt());
                    let s = surface(normal, v(albedo), gloss, metal);
                    let got = shade_linear(&s, &scene, 1.0).x;
                    // D · V · F, a white surface facing the light being 1
                    // (no π), spelled out: not the engine's function.
                    let (nl, nv) = (normal.dot(to_sun).max(0.0), normal.z);
                    let nh = normal.dot(h).max(0.0);
                    let d = a2 / (nh * nh * (a2 - 1.0) + 1.0).powi(2);
                    let mask = |c: f32, o: f32| o * (c * c * (1.0 - a2) + a2).sqrt();
                    let vis = 0.5 / (mask(nv, nl) + mask(nl, nv) + 1e-9);
                    let f = f0 + (1.0 - f0) * (1.0 - eye.dot(h)).powi(5);
                    let diffuse = albedo * (1.0 - metal) * 0.96;
                    let want = 0.8 * nl * (diffuse + d * vis * f);
                    let ends = [got, want].map(|c| encode((c + 0.05).min(1.0)) * 255.0);
                    sum += (ends[0] - ends[1]).abs();
                    count += 1;
                }
            }
        }
        sum / count as f32
    })
}

/// `metal_shine` over 50 balls: none is farther from the microfacet model
/// than without it, and what is all metal is on it.
#[test]
fn no_metals_highlight_gets_worse() {
    let (mut before, mut after, mut n) = (0.0, 0.0, 0);
    for metal in [0.1, 0.3, 0.6, 0.8, 1.0] {
        for albedo in [0.5, 0.9] {
            for gloss in [0.3, 0.45, 0.6, 0.8, 0.95] {
                let [was, is] = ball_errors(metal, albedo, gloss);
                println!("metal {metal}, albedo {albedo}, gloss {gloss}: {was:.2} -> {is:.2}");
                assert!(is < was, "{metal}, {albedo}, {gloss}: {was} -> {is}");
                if metal == 1.0 {
                    assert!(is < 0.3, "{albedo}, {gloss}: {is}");
                }
                (before, after, n) = (before + was, after + is, n + 1);
            }
        }
    }
    let (before, after) = (before / n as f32, after / n as f32);
    println!("{n} balls: {before:.2} -> {after:.2}");
    assert_eq!(n, 50);
    assert!(before > 10.5 && after < 2.4, "{before} -> {after}");
    // The rows of ADR 0083 the grid has not.
    for (metal, albedo, gloss, was, is) in [
        (0.6, 0.7, 0.45, 17.5, 6.2),
        (0.6, 0.7, 0.8, 1.2, 0.5),
        (1.0, 0.9, 0.9, 2.0, 0.1),
    ] {
        let got = ball_errors(metal, albedo, gloss);
        println!("metal {metal}, albedo {albedo}, gloss {gloss}: {got:.2?}");
        for (got, want) in got.iter().zip([was, is]) {
            assert!((got - want).abs() < 0.3, "{metal}, {gloss}: {got}, {want}");
        }
    }
}

/// The share is `metal · metal_shine`: halfway is the mean of the two
/// pictures, in each channel the metal's own color, lamps included; and
/// what is no metal keeps its highlight to the bit.
#[test]
fn a_metal_takes_its_share_of_each_lobe() {
    let gold = Vec3::new(1.0, 0.6, 0.2);
    let n = Vec3::new(0.3, 0.9, 0.2).normalized();
    let sun_dir = Vec3::new(-0.2, -1.0, 0.1);
    let eye = Vec3::new(1.0, 5.0, 1.0);
    let lamps = [LocalLight::point(
        Vec3::new(1.0, 2.0, 0.0),
        Color::WHITE,
        6.0,
    )];
    for (sun, locals) in [(0.7, &lamps[..0]), (0.0, &lamps[..])] {
        let lit = |metal: f32, metal_shine: f32| {
            let linear = LinearLight {
                sun: v(sun),
                ambient: Ambient::Flat(Vec3::ZERO),
                metal_shine,
                ..LinearLight::DEFAULT
            };
            let scene = LinearScene {
                linear: &linear,
                sun_dir,
                locals,
                wetness: 0.0,
                eye,
            };
            shade_linear(&surface(n, gold, 0.45, metal), &scene, 1.0)
        };
        near(lit(0.7, 0.5), (lit(0.7, 0.0) + lit(0.7, 1.0)) * 0.5, 1e-5);
        let whole = lit(1.0, 1.0);
        assert!(whole.x > 0.05, "{whole:?}");
        near(whole, gold * whole.x, 1e-5);
        assert_eq!(lit(0.0, 1.0), lit(0.0, 0.0));
    }
}

/// Neither is on unless asked for, and bad numbers ask for nothing.
#[test]
fn the_measured_terms_are_off_by_default() {
    assert_eq!(LinearLight::DEFAULT.metal_shine, 0.0);
    assert_eq!(Reflection::OFF.grazing, 0.0);
    assert_eq!(
        Reflection::from_ambient(&Ambient::Flat(v(0.2))).grazing,
        0.0
    );
    for (given, kept) in [
        (f32::NAN, 0.0),
        (f32::INFINITY, 0.0),
        (-2.0, 0.0),
        (0.25, 0.25),
        (7.0, 1.0),
    ] {
        let l = LinearLight {
            metal_shine: given,
            reflection: Reflection {
                grazing: given,
                ..SKY
            },
            ..LinearLight::DEFAULT
        }
        .finite();
        assert_eq!((l.metal_shine, l.reflection.grazing), (kept, kept));
    }
}
