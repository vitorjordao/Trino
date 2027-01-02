//! The CPU reference of parallax (issue #366, ADR 0122) against a brute-force
//! march of 4096 steps: smooth and stepped heights, every view down to the
//! silhouette's clip, both levels, the fade, the relief's shadow, mirrored
//! and turned pictures.

use std::f32::consts::TAU;

use trino_core::surface_set::{
    self as set, Frame, Hit, Parallax, march, march_height, march_reads,
};
use trino_core::{LayerBlend, SpriteId, SurfaceLayer, SurfaceLayers, SurfaceSetting, Vec2, Vec3};

/// A generator of numbers, 0..1.
struct Dice(u32);

impl Dice {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }

    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

/// A wall facing -Z, a metre wide and high for one repeat of its picture.
fn wall(turn: impl Fn(f32, f32) -> (f32, f32)) -> Frame {
    let world = [
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 0.0),
    ];
    let uv = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|(u, v)| {
        let (u, v) = turn(u, v);
        Vec2::new(u, v)
    });
    set::frame(world, uv, Vec3::new(0.0, 0.0, -1.0))
}

/// Hills that repeat, no feature narrower than a fifth of the picture.
fn smooth(uv: Vec2) -> f32 {
    let w = |a: f32, b: f32, at: f32| ((a * uv.x + b * uv.y + at) * TAU).sin();
    0.5 + 0.25 * w(1.0, 0.0, 0.1) + 0.15 * w(1.0, 2.0, 0.35) + 0.1 * w(-2.0, 1.0, 0.7)
}

/// Four blocks of different heights across a repeat, cliffs between.
fn stepped(uv: Vec2) -> f32 {
    let col = (uv.x.rem_euclid(1.0) * 4.0) as usize;
    let row = (uv.y.rem_euclid(1.0) * 4.0) as usize;
    [0.1, 0.9, 0.4, 0.7, 1.0, 0.3][(col * 3 + row * 5) % 6]
}

fn parallax(depth_mm: u16, steps: u8) -> Parallax {
    Parallax {
        depth_mm,
        steps,
        fade_dm: [120, 180],
        flags: Parallax::SHADOW,
    }
}

/// A unit direction to the eye whose angle to the wall's normal has this
/// cosine, turned `at` around it.
fn view(cos: f32, at: f32) -> Vec3 {
    let sin = (1.0 - cos * cos).sqrt();
    // The wall faces -Z.
    Vec3::new(sin * at.cos(), sin * at.sin(), -cos)
}

/// The first of 4096 steps whose ray is under the surface, as a depth 0..1.
fn fine(height: &dyn Fn(Vec2) -> f32, uv: Vec2, f: &Frame, v: Vec3, depth: f32) -> f32 {
    let (x, y, z) = (v.dot(f.t), v.dot(f.b), v.dot(f.n).max(Parallax::MIN_VIEW_Z));
    let full = (-x * f.per_m.x * depth / z, y * f.per_m.y * depth / z);
    const N: u32 = 4096;
    for i in 0..=N {
        let d = i as f32 / N as f32;
        let at = Vec2::new(uv.x + full.0 * d, uv.y + full.1 * d);
        if d >= 1.0 - height(at) {
            return d;
        }
    }
    1.0
}

#[test]
fn the_march_meets_the_surface_within_a_step() {
    let f = wall(|u, v| (u, v));
    let mut dice = Dice(0x9e37_79b9);
    let (mut worst, mut total, mut count) = (0.0f32, 0.0, 0);
    for _ in 0..600 {
        let uv = Vec2::new(dice.next(), dice.next());
        let v = view(dice.between(0.25, 1.0), dice.next() * TAU);
        let p = parallax(40, 32);
        let hit = march(&smooth, uv, &f, v, &p, 1.0, 2.0, SurfaceSetting::Medium);
        let n = set::steps_for(32, v.dot(f.n), 0.0);
        let want = fine(&smooth, uv, &f, v, p.depth());
        let err = (1.0 - hit.height - want).abs();
        // A linear search with a secant is never off by a whole step where
        // the surface is wider than a step.
        assert!(err <= 1.0 / n as f32 + 1e-3, "{err} at {n} steps, {v:?}");
        assert!(hit.steps <= n + 1 && hit.steps >= 1);
        worst = worst.max(err);
        total += err;
        count += 1;
    }
    let mean = total / count as f32;
    println!("smooth: mean {mean:.5}, worst {worst:.5} of the depth");
    assert!(mean < 0.004, "{mean}");
}

#[test]
fn more_steps_never_see_less_of_a_stepped_wall() {
    let f = wall(|u, v| (u, v));
    let error = |steps: u8| {
        let mut dice = Dice(0x1234_5678);
        let mut total = 0.0;
        for _ in 0..800 {
            let uv = Vec2::new(dice.next(), dice.next());
            // Grazing: 75 degrees from the normal.
            let v = view(0.26, dice.next() * TAU);
            let p = parallax(40, steps);
            let hit = march(&stepped, uv, &f, v, &p, 1.0, 2.0, SurfaceSetting::High);
            total += (1.0 - hit.height - fine(&stepped, uv, &f, v, p.depth())).abs();
        }
        total / 800.0
    };
    let (few, many, most) = (error(8), error(32), error(64));
    println!("stepped at 75 degrees: 8 {few:.4}, 32 {many:.4}, 64 {most:.4}");
    assert!(many < few * 0.5, "{few} {many}");
    assert!(most <= many * 1.05, "{many} {most}");
    // What is left is the cliffs, where the secant splits a step.
    assert!(many < 0.02, "{many}");
}

#[test]
fn steps_follow_the_angle_and_the_fade() {
    assert_eq!(set::steps_for(32, 0.0, 0.0), 32);
    assert_eq!(set::steps_for(32, 1.0, 0.0), 8);
    assert_eq!(set::steps_for(32, 0.0, 0.5), 16);
    assert_eq!(set::steps_for(64, 0.5, 0.0), 40);
    // Never under the fewest, never over what was asked for.
    assert_eq!(set::steps_for(8, 1.0, 0.99), 4);
    assert_eq!(set::steps_for(255, -1.0, 0.0), 64);
    assert_eq!(set::steps_for(1, 1.0, 0.0), 4);
    let p = parallax(40, 32);
    assert_eq!(p.fade(), (12.0, 18.0));
    assert_eq!(set::fade_of(&p, 11.9), 0.0);
    assert!((set::fade_of(&p, 15.0) - 0.5).abs() < 1e-6);
    assert_eq!(set::fade_of(&p, 18.0), 1.0);
    assert_eq!(set::fade_of(&p, 100.0), 1.0);
}

#[test]
fn past_the_fade_and_below_its_level_nothing_is_read() {
    let f = wall(|u, v| (u, v));
    let none = |_: Vec2| -> f32 { panic!("the height was read") };
    let uv = Vec2::new(0.3, 0.6);
    let v = view(0.3, 1.0);
    let p = parallax(40, 32);
    let flat = Hit {
        uv,
        height: 1.0,
        steps: 0,
        lift: 0.0,
    };
    for (dist, level) in [
        (18.0, SurfaceSetting::High),
        (50.0, SurfaceSetting::Low),
        (2.0, SurfaceSetting::Off),
    ] {
        assert_eq!(march(&none, uv, &f, v, &p, 1.0, dist, level), flat);
        assert_eq!(
            set::self_shadow(&none, &flat, &f, view(0.5, 0.0), &p, 1.0, dist),
            1.0
        );
    }
    let nothing = parallax(0, 32);
    assert_eq!(
        march(&none, uv, &f, v, &nothing, 1.0, 2.0, SurfaceSetting::High),
        flat
    );
}

#[test]
fn the_shift_shrinks_to_nothing_across_the_fade() {
    let f = wall(|u, v| (u, v));
    let p = parallax(60, 32);
    let mut dice = Dice(7);
    for _ in 0..200 {
        let uv = Vec2::new(dice.next(), dice.next());
        let v = view(dice.between(0.3, 1.0), dice.next() * TAU);
        for level in [SurfaceSetting::Low, SurfaceSetting::Medium] {
            let mut last: Option<Hit> = None;
            // From 11 m to past the end at 18.
            for i in 0..=800 {
                let dist = 11.0 + i as f32 * 0.01;
                let hit = march(&smooth, uv, &f, v, &p, 1.0, dist, level);
                if let Some(last) = last {
                    let step = (hit.uv.x - last.uv.x).hypot(hit.uv.y - last.uv.y);
                    // A centimetre of the way moves the read under a
                    // three hundredth of the picture: no jump.
                    assert!(step < 0.004, "{step} at {dist} m, {level:?}");
                }
                last = Some(hit);
            }
            let end = last.unwrap();
            assert_eq!((end.uv, end.steps), (uv, 0));
        }
    }
}

/// How a picture lies on the wall: a point of the wall to its coordinates.
type Turn = fn(f32, f32) -> (f32, f32);

#[test]
fn offset_limiting_never_passes_the_depth_and_the_march_lifts_what_it_reads() {
    // Upright, and sheared: the picture's two directions not at right angles.
    let pictures: [Turn; 2] = [|u, v| (u, v), |u, v| (u + 0.5 * v, v)];
    let p = parallax(50, 32);
    let mut dice = Dice(0xdead_beef);
    for turn in pictures {
        let f = wall(turn);
        // The longest the picture gets per metre of wall.
        let (a, b) = (turn(1.0, 0.0), turn(0.0, 1.0));
        let stretch = a.0.hypot(a.1) + b.0.hypot(b.1) - 1.0;
        for _ in 0..400 {
            let uv = Vec2::new(dice.next(), dice.next());
            let v = view(dice.between(0.02, 1.0), dice.next() * TAU);
            let low = march(&smooth, uv, &f, v, &p, 1.0, 2.0, SurfaceSetting::Low);
            let shift = (low.uv.x - uv.x).hypot(low.uv.y - uv.y);
            assert!(shift <= p.depth() * stretch * 1.0001, "{shift}");
            let hit = march(&smooth, uv, &f, v, &p, 1.0, 2.0, SurfaceSetting::Medium);
            // The point `lift` past the face along the ray is over the texel
            // read: what the sun's map is asked about, and the depth written.
            for h in [low, hit] {
                let moved = v * -h.lift;
                // (The wall's `u` is its x and its `v` goes down it.)
                let (du, dv) = turn(moved.x, -moved.y);
                if v.dot(f.n) >= Parallax::MIN_VIEW_Z {
                    assert!((uv.x + du - h.uv.x).abs() < 1e-5, "{v:?}");
                    assert!((uv.y + dv - h.uv.y).abs() < 1e-5, "{v:?}");
                }
            }
        }
    }
}

#[test]
fn a_mirrored_or_turned_picture_has_the_same_depth_and_shadow_side() {
    // The height is painted on the wall, so a turned picture is the inverse
    // turn of it: the same surface in the world.
    let pictures: [(Turn, Turn); 4] = [
        (|u, v| (u, v), |u, v| (u, v)),
        (|u, v| (-u, v), |u, v| (-u, v)),
        (|u, v| (v, -u), |a, b| (-b, a)),
        (|u, v| (v, u), |a, b| (b, a)),
    ];
    let p = parallax(60, 48);
    let mut dice = Dice(42);
    for _ in 0..100 {
        // A point of the wall, in metres.
        let (x, y) = (dice.next(), dice.next());
        let v = view(dice.between(0.3, 1.0), dice.next() * TAU);
        let sun = view(dice.between(0.2, 0.8), dice.next() * TAU);
        let mut first: Option<(Vec3, f32, f32)> = None;
        for (turn, back) in pictures {
            let f = wall(turn);
            let (u, w) = turn(x, y);
            let height = |uv: Vec2| {
                let (x, y) = back(uv.x, uv.y);
                smooth(Vec2::new(x, y))
            };
            let uv = Vec2::new(u, w);
            let hit = march(&height, uv, &f, v, &p, 1.0, 2.0, SurfaceSetting::High);
            let shade = set::self_shadow(&height, &hit, &f, sun, &p, 1.0, 2.0);
            // Where that reads the wall, in metres.
            let (hx, hy) = back(hit.uv.x, hit.uv.y);
            let got = (Vec3::new(hx, hy, 0.0), hit.height, shade);
            match first {
                None => first = Some(got),
                Some(f) => {
                    let d = got.0 - f.0;
                    assert!(d.dot(d) < 1e-9, "{:?} {:?}", got, f);
                    assert!((got.1 - f.1).abs() < 1e-4, "{:?} {:?}", got, f);
                    assert!((got.2 - f.2).abs() < 1e-3, "{:?} {:?}", got, f);
                }
            }
        }
    }
}

#[test]
fn the_relief_shades_what_lies_behind_its_high_side() {
    let f = wall(|u, v| (u, v));
    let p = parallax(100, 64);
    // A ridge at u 0.5 to 0.7, ground at 0 elsewhere.
    let ridge = |uv: Vec2| {
        let u = uv.x.rem_euclid(1.0);
        f32::from(u8::from((0.5..0.7).contains(&u)))
    };
    // The sun from the right (+u), low over the wall.
    let sun = view(0.4, 0.0);
    let at = |u: f32| {
        let uv = Vec2::new(u, 0.5);
        let hit = march(
            &ridge,
            uv,
            &f,
            view(1.0, 0.0),
            &p,
            1.0,
            2.0,
            SurfaceSetting::High,
        );
        set::self_shadow(&ridge, &hit, &f, sun, &p, 1.0, 2.0)
    };
    assert_eq!(at(0.45), 0.0, "the ground left of the ridge");
    assert_eq!(at(0.75), 1.0, "the ground right of it");
    assert_eq!(at(0.6), 1.0, "its top");
    // A sun behind the wall shades nothing here: the light's own side does.
    let uv = Vec2::new(0.45, 0.5);
    let hit = march(
        &ridge,
        uv,
        &f,
        view(1.0, 0.0),
        &p,
        1.0,
        2.0,
        SurfaceSetting::High,
    );
    let behind = Vec3::new(0.5, 0.0, 0.8);
    assert_eq!(
        set::self_shadow(&ridge, &hit, &f, behind, &p, 1.0, 2.0),
        1.0
    );
}

#[test]
fn the_depth_of_a_point_behind_the_face() {
    // 1 - near / z, and the point half as far again along the ray.
    let near = 0.05;
    let d = 1.0 - near / 4.0;
    assert!((set::depth_after(d, 2.0, 4.0) - (1.0 - near / 6.0)).abs() < 1e-6);
    assert_eq!(set::depth_after(d, 0.0, 4.0), d);
}

#[test]
fn a_layered_march_reads_the_two_heaviest() {
    assert_eq!(
        march_reads([0.0, 0.0, 0.0], [true; 3]),
        [true, false, false, false],
        "nothing painted: the base alone"
    );
    assert_eq!(
        march_reads([0.3, 0.9, 0.5], [true; 3]),
        [false, false, true, true]
    );
    // One slot: it and what is left of the base.
    assert_eq!(
        march_reads([0.4, 0.0, 0.0], [true; 3]),
        [true, true, false, false]
    );
    assert_eq!(
        march_reads([1.0, 0.0, 0.0], [true; 3]),
        [false, true, false, false]
    );
    // An empty slot weighs nothing.
    assert_eq!(
        march_reads([0.9, 0.9, 0.9], [false, true, false]),
        [true, false, true, false]
    );
    let l = SurfaceLayers::painted().with(
        1,
        SurfaceLayer::new(SpriteId::from_path("a"), 1.0, LayerBlend::Overlay),
    );
    let h = march_height(&l, [0.0, 0.5, 0.0], [0.4, 0.0, 0.9, 0.0]);
    assert!((h - 0.6).abs() < 1e-6, "{h}");
}

/// The share of the depth left to the march (`relief_edges`) is the depth
/// itself: half of it marches as half the depth does, and none of it leaves
/// the pixel where it is, in its own light.
#[test]
fn what_is_left_of_the_depth_is_the_depth() {
    let smooth = |uv: Vec2| 0.5 + 0.4 * (uv.x * 19.0).sin() * (uv.y * 13.0).cos();
    let f = wall(|u, v| (u, v));
    let mut dice = Dice(7);
    let (whole, half) = (parallax(80, 32), parallax(40, 32));
    let sun = view(0.4, 0.7);
    for _ in 0..200 {
        let uv = Vec2::new(dice.next(), dice.next());
        let v = view(dice.between(0.1, 1.0), dice.next() * TAU);
        for level in [SurfaceSetting::Low, SurfaceSetting::High] {
            let some = march(&smooth, uv, &f, v, &whole, 0.5, 2.0, level);
            assert_eq!(some, march(&smooth, uv, &f, v, &half, 1.0, 2.0, level));
            assert_eq!(
                set::self_shadow(&smooth, &some, &f, sun, &whole, 0.5, 2.0),
                set::self_shadow(&smooth, &some, &f, sun, &half, 1.0, 2.0),
            );
            let none = march(&smooth, uv, &f, v, &whole, 0.0, 2.0, level);
            assert_eq!((none.uv, none.lift, none.steps), (uv, 0.0, 0));
            assert_eq!(
                set::self_shadow(&smooth, &none, &f, sun, &whole, 0.0, 2.0),
                1.0
            );
        }
    }
}
