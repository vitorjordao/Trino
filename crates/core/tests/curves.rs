//! Keyframe curves and color gradients through the public API (issue #183), and
//! their use in a particle system's look. Expected values are worked out by
//! hand from the Hermite basis and the interpolation rules; the working is in
//! each test.

mod common;

use common::Recorder;
use trino_core::curve::{CurveError, auto_tangents};
use trino_core::render3d::Camera3;
use trino_core::{
    AlphaKey, Color, ColorKey, Curve, CurveKey, Emitter, Gradient, GradientMode, ParticleLook,
    ParticleSystem, Renderer, SpriteId, Vec2, Vec3, Wrap,
};

const INF: f32 = f32::INFINITY;

fn k(time: f32, value: f32, i: f32, o: f32) -> CurveKey {
    CurveKey::new(time, value, i, o)
}

fn at(keys: &[CurveKey], pre: Wrap, post: Wrap, t: f32) -> f32 {
    Curve::new(keys, pre, post).evaluate(t)
}

fn near(a: f32, b: f32, tol: f32, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
}

// --------------------------------------------------------------- Curve ----

#[test]
fn a_flat_pair_is_smoothstep() {
    // v0 = 0, v1 = 1, both slopes 0: h01(s) = 3s^2 - 2s^3.
    let keys = [k(0.0, 0.0, 0.0, 0.0), k(1.0, 1.0, 0.0, 0.0)];
    let c = |t| at(&keys, Wrap::Clamp, Wrap::Clamp, t);
    assert_eq!(c(0.0), 0.0);
    assert_eq!(c(0.5), 0.5); // 3/4 - 2/8
    near(c(0.25), 0.15625, 1e-7, "s = 1/4: 3/16 - 2/64"); // = 0.15625
    near(c(0.75), 0.84375, 1e-7, "s = 3/4: 27/16 - 54/64");
    assert_eq!(c(1.0), 1.0);
}

#[test]
fn matching_slopes_reproduce_a_straight_line() {
    // Slope 2 in and out between (1, 3) and (4, 9): the line 3 + 2 (t - 1).
    let keys = [k(1.0, 3.0, 2.0, 2.0), k(4.0, 9.0, 2.0, 2.0)];
    for t in [1.0f32, 1.7, 2.5, 3.99] {
        near(
            at(&keys, Wrap::Clamp, Wrap::Clamp, t),
            3.0 + 2.0 * (t - 1.0),
            2e-6,
            "line",
        );
    }
}

#[test]
fn tangents_shape_the_segment_and_are_scaled_by_its_length() {
    // dt = 2, v0 = 0 leaving at slope 2, v1 = 1 arriving at slope -1. At the
    // middle s = 1/2: h00 = 1/2, h10 = 1/8, h01 = 1/2, h11 = -1/8 so
    // 0.5 * 0 + (1/8) * 2 * 2 + 0.5 * 1 + (-1/8) * 2 * (-1) = 0.5 + 0.5 + 0.25.
    let keys = [k(0.0, 0.0, 0.0, 2.0), k(2.0, 1.0, -1.0, 0.0)];
    near(
        at(&keys, Wrap::Clamp, Wrap::Clamp, 1.0),
        1.25,
        1e-6,
        "overshoot",
    );
    // The same shape on a segment half as long reads the tangents per unit of
    // time: dt = 1, s = 1/2: 0 + (1/8) * 1 * 2 + 0.5 + (-1/8) * 1 * (-1) = 0.875.
    let keys = [k(0.0, 0.0, 0.0, 2.0), k(1.0, 1.0, -1.0, 0.0)];
    near(
        at(&keys, Wrap::Clamp, Wrap::Clamp, 0.5),
        0.875,
        1e-6,
        "dt = 1",
    );
    // The curve passes through every key exactly, on both sides of it.
    let keys = [
        k(0.0, 4.0, 0.0, 1.0),
        k(1.0, -2.0, 3.0, -1.0),
        k(2.5, 7.0, 0.0, 0.0),
    ];
    for key in keys {
        assert_eq!(at(&keys, Wrap::Clamp, Wrap::Clamp, key.time), key.value);
    }
}

#[test]
fn many_keys_find_their_segment() {
    // 0 -> 10 -> 0 with flat tangents: the halves are mirror images.
    let keys = [
        k(0.0, 0.0, 0.0, 0.0),
        k(1.0, 10.0, 0.0, 0.0),
        k(2.0, 0.0, 0.0, 0.0),
    ];
    let c = |t| at(&keys, Wrap::Clamp, Wrap::Clamp, t);
    assert_eq!(c(0.5), 5.0);
    assert_eq!(c(1.0), 10.0);
    assert_eq!(c(1.5), 5.0);
    near(c(0.25), 1.5625, 1e-6, "10 * h01(1/4)"); // 10 * 0.15625
    near(c(1.75), 1.5625, 1e-6, "mirror");
    // Seven keys: the binary search lands on the right one for every gap.
    let keys: Vec<CurveKey> = (0..7)
        .map(|i| k(i as f32, (i * i) as f32, 0.0, 0.0))
        .collect();
    for i in 0..6 {
        let mid = at(&keys, Wrap::Clamp, Wrap::Clamp, i as f32 + 0.5);
        // Flat tangents: the middle of a segment is the mean of its ends.
        near(
            mid,
            (keys[i].value + keys[i + 1].value) / 2.0,
            1e-5,
            "segment",
        );
    }
}

#[test]
fn an_infinite_tangent_makes_a_step() {
    let keys = [
        k(0.0, 5.0, 0.0, INF),
        k(1.0, 9.0, 0.0, 0.0),
        k(2.0, 1.0, -INF, 0.0),
    ];
    let c = |t| at(&keys, Wrap::Clamp, Wrap::Clamp, t);
    assert_eq!(c(0.0), 5.0);
    assert_eq!(c(0.5), 5.0);
    assert_eq!(c(0.999), 5.0);
    assert_eq!(c(1.0), 9.0);
    // An infinite arriving tangent steps the segment before its key.
    assert_eq!(c(1.5), 9.0);
    assert_eq!(c(2.0), 1.0);
}

#[test]
fn wrap_modes_extend_the_curve() {
    // value = time on [0, 2].
    let keys = [k(0.0, 0.0, 1.0, 1.0), k(2.0, 2.0, 1.0, 1.0)];
    let c = |pre, post, t| at(&keys, pre, post, t);
    // Clamp holds the ends.
    assert_eq!(c(Wrap::Clamp, Wrap::Clamp, -3.0), 0.0);
    assert_eq!(c(Wrap::Clamp, Wrap::Clamp, 7.0), 2.0);
    // Loop repeats the span: 2.5 is 0.5 into the next lap, -0.5 is 1.5 into the previous.
    near(c(Wrap::Loop, Wrap::Loop, 2.5), 0.5, 1e-6, "loop after");
    near(c(Wrap::Loop, Wrap::Loop, -0.5), 1.5, 1e-6, "loop before");
    near(c(Wrap::Loop, Wrap::Loop, 6.25), 0.25, 1e-6, "loop far");
    // Ping-pong goes there and back: 2.5 is on the way back (4 - 2.5), 4.5 is
    // the next forward lap, -0.5 is mirrored to 0.5.
    near(
        c(Wrap::PingPong, Wrap::PingPong, 2.5),
        1.5,
        1e-6,
        "ping-pong back",
    );
    near(
        c(Wrap::PingPong, Wrap::PingPong, 4.5),
        0.5,
        1e-6,
        "ping-pong forward",
    );
    near(
        c(Wrap::PingPong, Wrap::PingPong, -0.5),
        0.5,
        1e-6,
        "ping-pong before",
    );
    // Before and after are independent.
    assert_eq!(c(Wrap::Clamp, Wrap::Loop, -1.0), 0.0);
    near(
        c(Wrap::Clamp, Wrap::Loop, 3.0),
        1.0,
        1e-6,
        "loop after only",
    );
    assert_eq!(c(Wrap::Loop, Wrap::Clamp, 9.0), 2.0);
    // A curve that does not start at 0 wraps over its own span: [1, 3].
    let shifted = [k(1.0, 10.0, 0.0, 0.0), k(3.0, 20.0, 0.0, 0.0)];
    near(
        at(&shifted, Wrap::Loop, Wrap::Loop, 4.0),
        15.0,
        1e-4,
        "shifted loop",
    ); // 4 = 1 + 3 mod 2 -> 2 -> 15
    assert_eq!(at(&shifted, Wrap::Loop, Wrap::Loop, 3.0), 20.0);
}

#[test]
fn odd_inputs_give_a_value_and_never_a_panic() {
    assert_eq!(Curve::new(&[], Wrap::Clamp, Wrap::Clamp).evaluate(1.0), 0.0);
    let one = [k(5.0, 3.5, 9.0, 9.0)];
    for t in [-10.0, 5.0, 99.0] {
        assert_eq!(at(&one, Wrap::Loop, Wrap::PingPong, t), 3.5);
    }
    let keys = [k(0.0, 1.0, 0.0, 0.0), k(1.0, 2.0, 0.0, 0.0)];
    // A NaN time reads as the first key.
    assert_eq!(at(&keys, Wrap::Clamp, Wrap::Clamp, f32::NAN), 1.0);
    assert_eq!(at(&keys, Wrap::Clamp, Wrap::Clamp, INF), 2.0);
    assert_eq!(at(&keys, Wrap::Clamp, Wrap::Clamp, -INF), 1.0);
    // Two keys at one time (not valid) step instead of dividing by zero.
    let twins = [
        k(0.0, 1.0, 0.0, 0.0),
        k(0.0, 5.0, 0.0, 0.0),
        k(1.0, 9.0, 0.0, 0.0),
    ];
    let v = at(&twins, Wrap::Clamp, Wrap::Clamp, 0.0);
    assert!(v == 1.0 || v == 5.0, "{v}");
    // Out of order keys: some value, no panic.
    let unsorted = [
        k(2.0, 1.0, 0.0, 0.0),
        k(0.0, 2.0, 0.0, 0.0),
        k(1.0, 3.0, 0.0, 0.0),
    ];
    for t in [-1.0, 0.0, 0.5, 1.0, 1.5, 2.0, 3.0] {
        let _ = at(&unsorted, Wrap::Loop, Wrap::PingPong, t);
    }
    // A single point span cannot loop: it holds.
    let point = [k(1.0, 4.0, 0.0, 0.0), k(1.0, 4.0, 0.0, 0.0)];
    assert_eq!(at(&point, Wrap::Loop, Wrap::Loop, 9.0), 4.0);
}

#[test]
fn validate_names_the_first_problem() {
    let ok = [k(0.0, 0.0, 0.0, 0.0), k(1.0, 1.0, INF, 0.0)];
    assert_eq!(Curve::new(&ok, Wrap::Clamp, Wrap::Clamp).validate(), Ok(()));
    let valid = |keys: &[CurveKey]| Curve::new(keys, Wrap::Clamp, Wrap::Clamp).validate();
    assert_eq!(valid(&[]), Err(CurveError::Empty));
    assert_eq!(
        valid(&[k(0.0, 0.0, 0.0, 0.0), k(0.0, 1.0, 0.0, 0.0)]),
        Err(CurveError::NotIncreasing(1))
    );
    assert_eq!(
        valid(&[
            k(0.0, 0.0, 0.0, 0.0),
            k(2.0, 1.0, 0.0, 0.0),
            k(1.0, 1.0, 0.0, 0.0)
        ]),
        Err(CurveError::NotIncreasing(2))
    );
    assert_eq!(
        valid(&[k(0.0, f32::NAN, 0.0, 0.0)]),
        Err(CurveError::NotFinite(0))
    );
    assert_eq!(
        valid(&[k(0.0, 0.0, 0.0, 0.0), k(INF, 0.0, 0.0, 0.0)]),
        Err(CurveError::NotFinite(1))
    );
    assert_eq!(
        valid(&[k(0.0, 0.0, f32::NAN, 0.0)]),
        Err(CurveError::NotFinite(0))
    );
    let c = Curve::new(&ok, Wrap::Loop, Wrap::PingPong);
    assert_eq!(
        (c.span(), c.pre(), c.post(), c.keys().len()),
        ((0.0, 1.0), Wrap::Loop, Wrap::PingPong, 2)
    );
    assert_eq!(Curve::new(&[], Wrap::Clamp, Wrap::Clamp).span(), (0.0, 0.0));
}

#[test]
fn auto_tangents_are_central_differences_with_flat_ends() {
    // Even spacing: key 1's slope is (4 - 0) / (2 - 0) = 2 (values 0, 1, 4 at 0, 1, 2).
    let mut keys = [
        k(0.0, 0.0, 9.0, 9.0),
        k(1.0, 1.0, 9.0, 9.0),
        k(2.0, 4.0, 9.0, 9.0),
    ];
    auto_tangents(&mut keys);
    assert_eq!(
        keys.map(|k| (k.in_tangent, k.out_tangent)),
        [(0.0, 0.0), (2.0, 2.0), (0.0, 0.0)]
    );
    // Uneven spacing: (9 - 0) / (3 - 0) = 3 for the middle key of (0,0), (1,1), (3,9).
    let mut keys = [
        k(0.0, 0.0, 0.0, 0.0),
        k(1.0, 1.0, 0.0, 0.0),
        k(3.0, 9.0, 0.0, 0.0),
    ];
    auto_tangents(&mut keys);
    assert_eq!(keys[1].out_tangent, 3.0);
    // One key or none: left alone.
    let mut one = [k(0.0, 1.0, 5.0, 6.0)];
    auto_tangents(&mut one);
    assert_eq!((one[0].in_tangent, one[0].out_tangent), (5.0, 6.0));
    auto_tangents(&mut []);
}

#[test]
fn the_same_keys_give_the_same_bits() {
    // Evaluation is plain f32 arithmetic in a fixed order: calling it again, or
    // through a copy, gives the same bits.
    let keys = [
        k(0.0, 0.1, 0.3, 0.7),
        k(0.7, 2.3, -1.1, 0.4),
        k(1.9, -0.6, 2.0, 0.0),
    ];
    let c = Curve::new(&keys, Wrap::PingPong, Wrap::Loop);
    let d = c;
    for i in -300..600 {
        let t = i as f32 * 0.013;
        assert_eq!(c.evaluate(t).to_bits(), d.evaluate(t).to_bits());
    }
}

// ------------------------------------------------------------ Gradient ----

const RED: Color = Color::rgb(255, 0, 0);
const BLUE: Color = Color::rgb(0, 0, 255);

#[test]
fn blend_interpolates_each_channel_and_rounds_half_up() {
    let colors = [ColorKey::new(0.0, RED), ColorKey::new(1.0, BLUE)];
    let g = Gradient::new(&colors, &[], GradientMode::Blend);
    assert_eq!(g.evaluate(0.0), Color::rgba(255, 0, 0, 255));
    assert_eq!(g.evaluate(1.0), Color::rgba(0, 0, 255, 255));
    // Half way: r = 255 - 127.5 = 127.5 -> 128; b = 127.5 -> 128.
    assert_eq!(g.evaluate(0.5), Color::rgba(128, 0, 128, 255));
    // A quarter: r = 255 - 63.75 = 191.25 -> 191; b = 63.75 -> 64.
    assert_eq!(g.evaluate(0.25), Color::rgba(191, 0, 64, 255));
    // A tenth: r = 255 - 25.5 = 229.5 -> 230; b = 25.5 -> 26.
    assert_eq!(g.evaluate(0.1), Color::rgba(230, 0, 26, 255));
    // Outside the keys the ends hold.
    assert_eq!(g.evaluate(-4.0), Color::rgba(255, 0, 0, 255));
    assert_eq!(g.evaluate(9.0), Color::rgba(0, 0, 255, 255));
    assert_eq!(g.evaluate(f32::NAN), Color::rgba(255, 0, 0, 255));
}

#[test]
fn alpha_has_its_own_keys() {
    let colors = [ColorKey::new(0.0, RED), ColorKey::new(1.0, BLUE)];
    let alphas = [
        AlphaKey::new(0.0, 0),
        AlphaKey::new(0.5, 255),
        AlphaKey::new(1.0, 0),
    ];
    let g = Gradient::new(&colors, &alphas, GradientMode::Blend);
    assert_eq!(g.evaluate(0.0).a, 0);
    // A quarter: halfway up to 255 = 127.5 -> 128.
    assert_eq!(g.evaluate(0.25).a, 128);
    assert_eq!(g.evaluate(0.5).a, 255);
    assert_eq!(g.evaluate(0.75).a, 128);
    assert_eq!(g.evaluate(1.0).a, 0);
    // The color follows its own two keys, not the alpha's three.
    assert_eq!(g.evaluate(0.5), Color::rgba(128, 0, 128, 255));
    // The color key's own alpha is ignored.
    let c = [ColorKey::new(0.0, Color::rgba(10, 20, 30, 7))];
    assert_eq!(
        Gradient::new(&c, &[], GradientMode::Blend).evaluate(0.3),
        Color::rgba(10, 20, 30, 255)
    );
}

#[test]
fn three_keys_blend_between_the_right_pair() {
    let colors = [
        ColorKey::new(0.0, Color::rgb(0, 0, 0)),
        ColorKey::new(0.25, Color::rgb(200, 100, 0)),
        ColorKey::new(1.0, Color::rgb(0, 100, 200)),
    ];
    let g = Gradient::new(&colors, &[], GradientMode::Blend);
    // Half way through the first span: (100, 50, 0).
    assert_eq!(g.evaluate(0.125), Color::rgba(100, 50, 0, 255));
    assert_eq!(g.evaluate(0.25), Color::rgba(200, 100, 0, 255));
    // The middle of the second span, t = 0.625, f = 0.5: (100, 100, 100).
    assert_eq!(g.evaluate(0.625), Color::rgba(100, 100, 100, 255));
}

#[test]
fn fixed_holds_each_key_up_to_its_own_time() {
    let colors = [ColorKey::new(0.5, RED), ColorKey::new(1.0, BLUE)];
    let alphas = [AlphaKey::new(0.25, 10), AlphaKey::new(0.75, 200)];
    let g = Gradient::new(&colors, &alphas, GradientMode::Fixed);
    // Color: red until 0.5 (inclusive), blue after, including past the end.
    for t in [-1.0f32, 0.0, 0.3, 0.5] {
        assert_eq!((g.evaluate(t).r, g.evaluate(t).b), (255, 0), "t = {t}");
    }
    for t in [0.5001f32, 0.7, 1.0, 5.0] {
        assert_eq!((g.evaluate(t).r, g.evaluate(t).b), (0, 255), "t = {t}");
    }
    // Alpha: 10 up to 0.25, 200 from there.
    assert_eq!(g.evaluate(0.0).a, 10);
    assert_eq!(g.evaluate(0.25).a, 10);
    assert_eq!(g.evaluate(0.2501).a, 200);
    assert_eq!(g.evaluate(9.0).a, 200);
}

#[test]
fn empty_and_single_key_gradients_are_defined() {
    let empty = Gradient::new(&[], &[], GradientMode::Blend);
    assert_eq!(empty.evaluate(0.3), Color::rgba(255, 255, 255, 255));
    let one = [ColorKey::new(0.4, BLUE)];
    let one_a = [AlphaKey::new(0.4, 99)];
    for mode in [GradientMode::Blend, GradientMode::Fixed] {
        let g = Gradient::new(&one, &one_a, mode);
        for t in [-1.0f32, 0.4, 3.0] {
            assert_eq!(g.evaluate(t), Color::rgba(0, 0, 255, 99));
        }
    }
    let g = Gradient::new(&one, &one_a, GradientMode::Fixed);
    assert_eq!(
        (g.colors().len(), g.alphas().len(), g.mode()),
        (1, 1, GradientMode::Fixed)
    );
    // Keys at one time do not divide by zero.
    let twins = [ColorKey::new(0.5, RED), ColorKey::new(0.5, BLUE)];
    let t = Gradient::new(&twins, &[], GradientMode::Blend);
    for x in [0.0f32, 0.5, 1.0] {
        let c = t.evaluate(x);
        assert!(c.r == 255 || c.r == 0, "{c:?}");
    }
}

// ------------------------------------------------------------ particles ----

const SPARK: Emitter = Emitter {
    sprite: SpriteId(0x5A0F),
    rate: 0.0,
    life: (1.0, 1.0),
    speed: (0.0, 0.0),
    direction: Vec3::new(0.0, 1.0, 0.0),
    spread: 0.0,
    gravity: Vec3::ZERO,
    size: (0.2, 1.0),
    color: (
        Color::rgba(255, 255, 255, 255),
        Color::rgba(100, 100, 100, 0),
    ),
    frames: 0,
    frame_size: Vec2::ZERO,
};

fn billboards(p: &ParticleSystem<8>, look: Option<&ParticleLook>) -> Vec<(Vec2, Color)> {
    let mut r = Recorder::new();
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -6.0),
        target: Vec3::ZERO,
        fov_y: 1.0,
        ..Camera3::DEFAULT
    });
    r.begin_frame(Color::BLACK);
    match look {
        Some(l) => p.draw_with(&mut r, l),
        None => p.draw(&mut r),
    }
    r.end_frame();
    r.billboards()
        .iter()
        .map(|(_, _, b, _)| (b.size, b.tint))
        .collect()
}

#[test]
fn a_particle_look_replaces_the_linear_size_and_tint() {
    let mut p: ParticleSystem<8> = ParticleSystem::new(SPARK, 3);
    p.emitting = false;
    p.burst(1);
    p.update(0.25); // age 0.25 of a life of 1.0: t = 0.25.

    // With no look, draw_with is draw: the emitter's linear 0.2 -> 1.0.
    assert_eq!(
        billboards(&p, Some(&ParticleLook::LINEAR)),
        billboards(&p, None)
    );
    let (size, tint) = billboards(&p, None)[0];
    near(size.x, 0.2 + 0.8 * 0.25, 1e-6, "linear size");
    assert_eq!(tint.a, 191); // 255 -> 0 at a quarter, truncated: 255 - 63.75 = 191.25

    // A size curve that peaks at 0.5 of the life (flat ends: 0 -> 2 -> 0).
    let keys = [
        k(0.0, 0.0, 0.0, 0.0),
        k(0.5, 2.0, 0.0, 0.0),
        k(1.0, 0.0, 0.0, 0.0),
    ];
    let curve = Curve::new(&keys, Wrap::Clamp, Wrap::Clamp);
    // A tint that goes red to blue.
    let colors = [ColorKey::new(0.0, RED), ColorKey::new(1.0, BLUE)];
    let gradient = Gradient::new(&colors, &[], GradientMode::Blend);
    let look = ParticleLook {
        size: Some(curve),
        color: Some(gradient),
    };
    let (size, tint) = billboards(&p, Some(&look))[0];
    // At t = 0.25 the curve is 2 * h01(0.5) = 1.0 on the rising half (s = 0.5).
    near(size.x, 1.0, 1e-6, "curve size");
    assert_eq!(size.x, size.y);
    assert_eq!(tint, gradient.evaluate(0.25));
    assert_eq!(tint, Color::rgba(191, 0, 64, 255));

    // Either half of the look can be left to the emitter.
    let only_size = ParticleLook {
        size: Some(curve),
        ..ParticleLook::LINEAR
    };
    assert_eq!(
        billboards(&p, Some(&only_size))[0].1,
        billboards(&p, None)[0].1
    );
    let only_color = ParticleLook {
        color: Some(gradient),
        ..ParticleLook::LINEAR
    };
    assert_eq!(
        billboards(&p, Some(&only_color))[0].0,
        billboards(&p, None)[0].0
    );
}
