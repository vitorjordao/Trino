//! A sky mirrored by table, the ambient's horizon and the cone's curve
//! (issue #299, ADR 0089). The skies here are bright in a thin band at the
//! horizon; what a metal shows of them is integrated here, sample by sample,
//! apart from the engine's own bake.

use trino_core::lit::{
    self, Ambient, ConeFade, LinearLight, LinearScene, LinearSurface, LocalFalloff, Reflection,
    SkyId, SkyTable,
};
use trino_core::post::encode;
use trino_core::reflection::BRIGHTEST;
use trino_core::{Color, LocalLight, Vec3};

const GLOSSES: [f32; 5] = [0.2, 0.4, 0.6, 0.8, 0.95];

fn v(x: f32) -> Vec3 {
    Vec3::new(x, x, x)
}

/// Fades over both sides of the horizon: a tenth of the height above it, a
/// twenty-fifth below.
fn band(y: f32) -> Vec3 {
    let k = if y > 0.0 {
        (-y / 0.10).exp()
    } else {
        (y / 0.04).exp()
    };
    let far = if y > 0.0 {
        Vec3::new(0.10, 0.18, 0.40)
    } else {
        Vec3::new(0.06, 0.05, 0.04)
    };
    far + (Vec3::new(1.0, 0.85, 0.65) - far) * k
}

/// Cut hard at the horizon: a table can only blur the step.
fn cut(y: f32) -> Vec3 {
    if y >= 0.0 {
        v(0.25) + v(0.75) * (-y / 0.05).exp()
    } else {
        v(0.06)
    }
}

fn shown(c: Vec3) -> [f32; 3] {
    [c.x, c.y, c.z].map(|c| encode(c.clamp(0.0, 1.0)) * 255.0)
}

/// The mean and the worst of a series of differences between colors, in
/// 1/255 of the display.
#[derive(Default)]
struct Off {
    sum: f32,
    n: u32,
    worst: f32,
}

impl Off {
    fn add(&mut self, got: Vec3, want: Vec3) {
        for (a, b) in shown(got).into_iter().zip(shown(want)) {
            self.sum += (a - b).abs();
            self.n += 1;
            self.worst = self.worst.max((a - b).abs());
        }
    }

    fn mean(&self) -> f32 {
        self.sum / self.n as f32
    }
}

/// The GGX lobe of a gloss around height `y`, the normal and the eye along
/// it, over `sky`: a grid of half vectors, in `f64`.
fn around(sky: &dyn Fn(f32) -> Vec3, y: f32, gloss: f32) -> Vec3 {
    let a2 = (1.0 - gloss as f64).powi(4);
    let (y, across) = (y as f64, (1.0 - y as f64 * y as f64).max(0.0).sqrt());
    let (mut sum, mut weight) = ([0.0f64; 3], 0.0f64);
    let (rings, turns) = (96, 40);
    for i in 0..rings {
        let u = (i as f64 + 0.5) / rings as f64;
        let c = ((1.0 - u) / (1.0 + (a2 - 1.0) * u)).sqrt();
        let nl = 2.0 * c * c - 1.0;
        if nl <= 0.0 {
            continue;
        }
        for j in 0..turns {
            let p = core::f64::consts::PI * (j as f64 + 0.5) / turns as f64;
            let h = (1.0 - c * c).sqrt() * p.cos() * across + c * y;
            let l = sky((2.0 * c * h - y).clamp(-1.0, 1.0) as f32);
            for (s, l) in sum.iter_mut().zip([l.x, l.y, l.z]) {
                *s += l as f64 * nl;
            }
            weight += nl;
        }
    }
    let [x, y, z] = sum.map(|s| (s / weight) as f32);
    Vec3::new(x, y, z)
}

/// [`around`] at every height, looked up between steps of 1/200.
struct Blurred(Vec<Vec3>);

impl Blurred {
    fn new(sky: &dyn Fn(f32) -> Vec3, gloss: f32) -> Blurred {
        Blurred(
            (0..=400)
                .map(|i| around(sky, i as f32 / 200.0 - 1.0, gloss))
                .collect(),
        )
    }

    fn at(&self, y: f32) -> Vec3 {
        let x = (y + 1.0).clamp(0.0, 2.0) * 200.0;
        let i = (x as usize).min(399);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f32)
    }
}

/// The microfacet model whole (the glTF specification's: GGX, Smith's
/// masking, Schlick's Fresnel) over `sky`, for the normal `n` and the eye
/// `e`: what no table by height and gloss holds exactly.
fn microfacet(sky: &dyn Fn(f32) -> Vec3, n: Vec3, e: Vec3, gloss: f32, f0: f32) -> Vec3 {
    let a2 = (1.0 - gloss).powi(4);
    let nv = n.dot(e).max(1e-4);
    let side = if n.x.abs() < 0.5 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    let t = n.cross(side).normalized();
    let b = n.cross(t);
    let g1 = |c: f32| 2.0 * c / (c + (a2 + (1.0 - a2) * c * c).sqrt());
    let (rings, turns) = (48, 48);
    let mut sum = Vec3::ZERO;
    for i in 0..rings {
        let u = (i as f32 + 0.5) / rings as f32;
        let c = ((1.0 - u) / (1.0 + (a2 - 1.0) * u)).sqrt();
        let s = (1.0 - c * c).sqrt();
        for j in 0..turns {
            let p = core::f32::consts::TAU * (j as f32 + 0.5 * (i % 2) as f32) / turns as f32;
            let h = t * (s * p.cos()) + b * (s * p.sin()) + n * c;
            let vh = e.dot(h);
            let l = h * (2.0 * vh) - e;
            let nl = n.dot(l);
            if vh <= 0.0 || nl <= 0.0 {
                continue;
            }
            let f = f0 + (1.0 - f0) * (1.0 - vh).powi(5);
            sum += sky(l.y.clamp(-1.0, 1.0)) * (g1(nl) * g1(nv) * vh / (c * nv) * f);
        }
    }
    sum * (1.0 / (rings * turns) as f32)
}

/// Three colors as near to `sky` as they get, over even steps of height.
fn three(sky: &dyn Fn(f32) -> Vec3) -> Reflection {
    let at =
        |c: &[Vec3; 3], y: f32| c[1] + (c[0] - c[1]) * y.max(0.0) + (c[2] - c[1]) * (-y).max(0.0);
    let mut c = [sky(1.0), sky(0.0), sky(-1.0)];
    for _ in 0..400 {
        let mut push = [Vec3::ZERO; 3];
        for i in 0..200 {
            let y = (i as f32 + 0.5) / 100.0 - 1.0;
            let d = sky(y) - at(&c, y);
            push[0] += d * y.max(0.0);
            push[1] += d * (1.0 - y.abs());
            push[2] += d * (-y).max(0.0);
        }
        for (c, p) in c.iter_mut().zip(push) {
            *c += p * (1.0 / 100.0);
        }
    }
    Reflection {
        sky: c[0],
        horizon: c[1],
        ground: c[2],
        strength: 1.0,
        grazing: 0.0,
    }
}

/// The normals of a ball seen from `eye` on a grid, and the cosines.
fn sphere(steps: i32, mut each: impl FnMut(Vec3, Vec3)) {
    for tilt in [-0.1f32, 0.13] {
        let eye = Vec3::new(0.0, tilt.sin(), tilt.cos());
        let up = Vec3::new(0.0, tilt.cos(), -tilt.sin());
        for i in -steps..=steps {
            for j in -steps..=steps {
                let k = steps as f32 + 0.5;
                let (x, y) = (i as f32 / k, j as f32 / k);
                let across = x * x + y * y;
                if across < 0.98 {
                    let n = Vec3::new(x, 0.0, 0.0) + up * y + eye * (1.0 - across).sqrt();
                    each(n, eye);
                }
            }
        }
    }
}

/// The table alone: every height of the sky, blurred by every gloss, the
/// ones between its rows too.
#[test]
fn a_table_holds_a_banded_sky() {
    for (name, sky, most) in [
        ("band", &band as &dyn Fn(f32) -> Vec3, 4.0),
        ("cut", &cut, 5.0),
    ] {
        let table = SkyTable::bake(sky);
        for gloss in GLOSSES.into_iter().chain([0.0, 0.27, 0.5, 0.7, 0.87]) {
            let mut off = Off::default();
            for i in 0..240 {
                let y = (i as f32 + 0.5) / 120.0 - 1.0;
                off.add(table.at(y, 1.0 - gloss), around(sky, y, gloss));
            }
            println!(
                "{name}, gloss {gloss}: {:.2}, worst {:.1}",
                off.mean(),
                off.worst
            );
            assert!(off.mean() < 1.0 && off.worst < most, "{name}, {gloss}");
        }
    }
}

/// Issue #299's metal spheres, before (the three colors nearest to the sky)
/// and after, in 1/255 of the display.
///
/// First against the law of `grazing` times the sky blurred around the
/// mirrored eye, the acceptance's 2 and 6. Then, without `grazing`, against
/// the microfacet integral whole: the table is right about the sky and the
/// lobe is not round at the rim, which no table by height holds.
#[test]
fn a_metal_sphere_shows_the_band() {
    let table = SkyTable::bake(&band);
    let three = three(&band);
    let albedo = 0.9;
    for (gloss, whole) in GLOSSES.into_iter().zip([2.4, 2.5, 3.3, 2.1, 0.5]) {
        let blurred = Blurred::new(&band, gloss);
        let errors = |table: Option<&SkyTable>, grazing: f32| {
            let r = Reflection { grazing, ..three };
            let (mut round, mut full) = (Off::default(), Off::default());
            let steps = if grazing > 0.0 { 20 } else { 7 };
            sphere(steps, |n, eye| {
                let nv = n.dot(eye);
                let got = r.mirrored_by(table, n, eye, gloss, v(albedo), 1.0);
                if grazing > 0.0 {
                    // The law spelled out: a metal's edge is 1.
                    let share = (albedo + (1.0 - albedo) * (1.0 - nv).powi(4))
                        / (1.0 + (1.0 - gloss).powi(4));
                    round.add(got, blurred.at(2.0 * nv * n.y - eye.y) * share);
                } else {
                    full.add(got, microfacet(&band, n, eye, gloss, albedo));
                }
            });
            if grazing > 0.0 { round } else { full }
        };
        let [before, after] = [None, Some(&table)].map(|t| errors(t, 1.0));
        let [was, is] = [None, Some(&table)].map(|t| errors(t, 0.0));
        println!(
            "gloss {gloss}: the law {:.2}/{:.1} -> {:.2}/{:.1}; the integral whole {:.2}/{:.1} -> {:.2}/{:.1}",
            before.mean(),
            before.worst,
            after.mean(),
            after.worst,
            was.mean(),
            was.worst,
            is.mean(),
            is.worst,
        );
        assert!(after.mean() <= 2.0 && after.worst <= 6.0, "{gloss}");
        assert!(before.mean() > 8.0 * after.mean(), "{gloss}");
        // Straight at the eye the table is the integral; toward the rim the
        // lobe is no longer round, and no table by height alone holds that.
        assert!(is.mean() <= whole && is.mean() < was.mean(), "{gloss}");
    }
}

/// A mirror shows the sky's own color at the mirrored height, by hand; the
/// strength multiplies it, up to what a target holds, and nothing of the
/// three colors is left.
#[test]
fn a_polished_metal_reads_its_row() {
    let mut table = SkyTable::bake(&|_| v(0.5));
    table.cells[0] = core::array::from_fn(|i| v(SkyTable::height(i)));
    let r = Reflection {
        sky: v(9.0),
        horizon: v(9.0),
        ground: v(9.0),
        strength: 2.0,
        grazing: 0.0,
    };
    let eye = Vec3::new(0.0, 0.0, -1.0);
    let n = Vec3::new(0.0, 0.6, -0.8);
    for grazing in [0.0, 1.0] {
        let r = Reflection { grazing, ..r };
        // 2 · 0.6 · 0.8, twice; the shares of a white metal are 1.
        let c = r.mirrored_by(Some(&table), n, eye, 1.0, v(1.0), 1.0);
        assert!((c.x - 1.92).abs() < 0.01, "{c:?}");
        // The matte rows are the flat ones: no height counts.
        let c = r.mirrored_by(Some(&table), n, eye, 0.0, v(1.0), 1.0).x;
        let white = Reflection {
            sky: v(0.5),
            horizon: v(0.5),
            ground: v(0.5),
            ..r
        };
        assert!((c - white.mirrored(n, eye, 0.0, v(1.0), 1.0).x).abs() < 1e-3);
    }
    let blinding = SkyTable::bake(&|_| v(1e9)).finite();
    let c = r.mirrored_by(Some(&blinding), n, eye, 1.0, v(1.0), 1.0);
    assert!((c.x - BRIGHTEST).abs() < BRIGHTEST * 0.01, "{c:?}");
}

/// The columns are their heights' own, symmetric and rising; so the rows.
#[test]
fn the_cells_are_where_they_say() {
    let table = SkyTable::bake(&|y| v(y + 1.0));
    for i in 0..SkyTable::HEIGHTS {
        let y = SkyTable::height(i);
        assert!((y + SkyTable::height(SkyTable::HEIGHTS - 1 - i)).abs() < 1e-6);
        assert!((table.cells[0][i].x - (y + 1.0)).abs() < 1e-6);
        assert!((table.at(y, 0.0).x - (y + 1.0)).abs() < 1e-3, "{y}");
    }
    let last = SkyTable::ROUGHNESSES - 1;
    assert_eq!(SkyTable::height(0), -1.0);
    assert!((SkyTable::roughness(last) - 1.0).abs() < 1e-5);
    for j in 0..=last {
        let got = table.at(1.0, SkyTable::roughness(j)).x;
        assert!((got - table.cells[j][SkyTable::HEIGHTS - 1].x).abs() < 2e-3);
    }
    // Out of range reads the nearest.
    assert_eq!(table.at(9.0, -1.0), table.at(1.0, 0.0));
}

/// Infinity is as bright as any number past the brightest, in the closure
/// and in a cell; the lobes around it stay finite.
#[test]
fn an_infinite_sky_is_the_brightest() {
    let sun = |c: f32| SkyTable::bake(&|y| v(if y > 0.9 { c } else { 0.1 }));
    let table = sun(f32::INFINITY);
    assert_eq!(table, sun(1e30));
    assert_eq!(table, table.finite());
    assert_eq!(table.cells[0][SkyTable::HEIGHTS - 1], v(BRIGHTEST));
    assert_eq!(table.cells[0][0], v(0.1));
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "is NaN")]
fn a_nan_sky_is_said_in_a_debug_build() {
    SkyTable::bake(&|y| v(y.powf(0.5)));
}

#[test]
fn bad_cells_are_black() {
    let mut table = SkyTable::bake(&|_| v(0.5));
    table.cells[3][4] = Vec3::new(f32::NAN, -1.0, f32::INFINITY);
    table.cells[3][5] = v(1e30);
    let t = table.finite();
    assert_eq!(t.cells[3][4], Vec3::new(0.0, 0.0, BRIGHTEST));
    assert_eq!(t.cells[3][5], v(BRIGHTEST));
    assert_eq!(t.cells[2], table.cells[2]);
}

/// Off by default, dead without a reflection, and named by its frame.
#[test]
fn a_light_names_its_table() {
    let id = SkyId::new(3, 70);
    assert_eq!(
        (id.slot(), id.is_of(70), id.is_of(71)),
        (Some(3), true, false)
    );
    assert_eq!((SkyId::NONE.slot(), SkyId::NONE.is_of(0)), (None, false));
    assert_eq!(LinearLight::DEFAULT.sky_table, SkyId::NONE);
    let dead = LinearLight {
        sky_table: id,
        ..LinearLight::DEFAULT
    };
    assert_eq!(dead.finite().sky_table, SkyId::NONE);
    let on = LinearLight {
        reflection: Reflection {
            strength: 0.5,
            ..Reflection::OFF
        },
        ..dead
    };
    assert_eq!(on.finite().sky_table, id);
}

/// The ambient's horizon on spheres in the shade: a sky bright at the
/// horizon, gathered by a white matte surface, against the two colors and
/// the three nearest to it. By how much the third helps is what is held.
#[test]
fn a_third_color_brings_the_ambients_horizon() {
    let sky = |y: f32| band(y) + v(0.6) * (1.0 - y.abs()).powi(3);
    // What a matte surface facing a height gathers: a grid over the sphere.
    let gathered = |ny: f32| {
        let (mut sum, mut weight) = (Vec3::ZERO, 0.0);
        let across = (1.0 - ny * ny).max(0.0).sqrt();
        for i in 0..200 {
            let y = (i as f32 + 0.5) / 100.0 - 1.0;
            let r = (1.0 - y * y).sqrt();
            for j in 0..64 {
                let a = core::f32::consts::TAU * (j as f32 + 0.5) / 64.0;
                let k = (r * a.cos() * across + y * ny).max(0.0);
                sum += sky(y) * k;
                weight += k;
            }
        }
        sum * (1.0 / weight)
    };
    let (up, across, down) = (gathered(1.0), gathered(0.0), gathered(-1.0));
    let ambient = |equator| Ambient::Trilight {
        sky: up,
        equator,
        ground: down,
    };
    let two = ambient((up + down) * 0.5);
    let three = ambient(across);
    let harmonics = Ambient::Sh(lit::AmbientSh::from_radiance(48, &|d| sky(d.y)));
    let (mut was, mut is, mut nine) = (Off::default(), Off::default(), Off::default());
    for i in 0..=80 {
        let y = i as f32 / 40.0 - 1.0;
        let n = Vec3::new((1.0 - y * y).max(0.0).sqrt(), y, 0.0);
        let want = gathered(y) * 0.8;
        was.add(two.eval(n) * 0.8, want);
        is.add(three.eval(n) * 0.8, want);
        nine.add(harmonics.eval(n) * 0.8, want);
    }
    println!(
        "two colors {:.1}/{:.1}, three {:.1}/{:.1}, harmonics {:.1}/{:.1}",
        was.mean(),
        was.worst,
        is.mean(),
        is.worst,
        nine.mean(),
        nine.worst
    );
    assert!(is.mean() * 3.0 < was.mean() && is.mean() < 9.0);
    // Two colors is what three give with the equator halfway, exactly.
    let n = Vec3::new(0.8, 0.6, 0.0);
    let half = up * 0.8 + down * 0.2;
    let d = two.eval(n) - half;
    assert!(d.dot(d) < 1e-10);
}

/// The two curves by hand, what each falloff takes by itself, and a wall
/// under a spot at a quarter of the way in.
#[test]
fn a_cone_fades_by_the_curve_it_is_told() {
    use LocalFalloff::{InverseSquare, Smooth};
    for f in [Smooth, InverseSquare] {
        assert_eq!(ConeFade::Smooth.at(0.25, f), 0.15625);
        assert_eq!(ConeFade::Squared.at(0.25, f), 0.0625);
        for c in [ConeFade::Falloff, ConeFade::Smooth, ConeFade::Squared] {
            assert_eq!(
                [-1.0, 0.0, 1.0, 2.0].map(|t| c.at(t, f)),
                [0.0, 0.0, 1.0, 1.0]
            );
        }
    }
    assert_eq!(ConeFade::Falloff.at(0.5, Smooth), 0.5);
    assert_eq!(ConeFade::Falloff.at(0.5, InverseSquare), 0.25);
    assert_eq!(LinearLight::DEFAULT.cone, ConeFade::Falloff);

    // A spot two above a floor, straight down; the point whose cosine is a
    // quarter of the way from the outer angle's to the inner one's.
    let (inner, outer) = (0.3f32, 0.7f32);
    let c = outer.cos() + (inner.cos() - outer.cos()) * 0.25;
    let at = Vec3::new(2.0 * (1.0 - c * c).sqrt() / c, 0.0, 0.0);
    let down = Vec3::new(0.0, -1.0, 0.0);
    let lamp = LocalLight::spot(
        Vec3::new(0.0, 2.0, 0.0),
        down,
        inner,
        outer,
        Color::WHITE,
        9.0,
    );
    let shade = |falloff, cone| {
        let linear = LinearLight {
            sun: Vec3::ZERO,
            falloff,
            cone,
            ..LinearLight::DEFAULT
        };
        let s = LinearSurface {
            pos: at,
            normal: down * -1.0,
            albedo: v(1.0),
            emissive: Vec3::ZERO,
            gloss: 0.0,
            metal: 0.0,
        };
        let scene = LinearScene {
            linear: &linear,
            sun_dir: down,
            locals: &[lamp],
            wetness: 0.0,
            eye: Vec3::new(0.0, 5.0, 0.0),
        };
        lit::shade_linear(&s, &scene, 1.0).x
    };
    for f in [Smooth, InverseSquare] {
        // (The core's cosine is a polynomial: a thousandth off.)
        let ratio = shade(f, ConeFade::Squared) / shade(f, ConeFade::Smooth);
        assert!((ratio - 0.4).abs() < 0.01, "{ratio}");
    }
    assert_eq!(
        shade(Smooth, ConeFade::Falloff),
        shade(Smooth, ConeFade::Smooth)
    );
    let own = shade(InverseSquare, ConeFade::Falloff);
    assert_eq!(own, shade(InverseSquare, ConeFade::Squared));
}
