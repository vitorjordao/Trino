//! Issue #374: the wind's CPU reference.

use trino_core::wind::{SWAY_STEPS, Wind, sway_steps};
use trino_core::{Caps, Vec2, Vec3};

const WIND: Wind = Wind {
    direction: Vec2 { x: 3.0, y: 4.0 },
    strength: 0.4,
    gust: 0.8,
    gust_size: 5.0,
    gust_speed: 2.0,
    flutter: 0.03,
};

#[test]
fn only_the_native_and_web_tables_sway() {
    const {
        assert!(Caps::PC.wind_sway && Caps::WEB.wind_sway);
        assert!(!Caps::N64.wind_sway && !Caps::N64_EXPANDED.wind_sway);
        assert!(!Caps::N3DS.wind_sway && !Caps::N3DS_NEW.wind_sway);
    }
}

#[test]
fn calm_moves_nothing_and_the_root_stays() {
    let root = Vec3::new(1.0, 2.0, 3.0);
    let calm = Wind::CALM.at_time(7.0);
    assert_eq!(
        calm.sway(root, root + Vec3::new(0.2, 1.0, 0.1), SWAY_STEPS),
        Vec3::ZERO
    );
    let f = WIND.at_time(1.25);
    assert_eq!(
        f.sway(root, root + Vec3::new(0.5, 0.0, 0.5), SWAY_STEPS),
        Vec3::ZERO
    );
    assert_eq!(
        f.sway(root, root + Vec3::new(0.0, -1.0, 0.0), SWAY_STEPS),
        Vec3::ZERO
    );
    assert_eq!(f.sway(root, root + Vec3::new(0.0, 1.0, 0.0), 0), Vec3::ZERO);
    assert_eq!(sway_steps(0.0), 0);
    assert_eq!(sway_steps(0.5), 8);
    assert_eq!(sway_steps(9.0), SWAY_STEPS);
}

#[test]
fn higher_bends_more_along_the_wind_and_within_reach() {
    let f = WIND.at_time(0.5);
    let dir = f.dir;
    assert!((dir.x - 0.6).abs() < 1e-3 && (dir.y - 0.8).abs() < 1e-3);
    let steady = Wind {
        flutter: 0.0,
        ..WIND
    }
    .at_time(0.5);
    let root = Vec3::ZERO;
    let at = |h: f32| steady.sway(root, Vec3::new(0.0, h, 0.0), SWAY_STEPS);
    let along = |d: Vec3| d.x * dir.x + d.z * dir.y;
    assert!(along(at(0.5)) > 0.0);
    assert!(
        along(at(1.0)) > 2.0 * along(at(0.5)),
        "bends more than linearly"
    );
    assert!(at(1.0).y < 0.0, "a leaning tip comes down");
    // A slender blade and a tree never leave their culling sphere.
    for k in 0..400 {
        let t = k as f32 * 0.17;
        let f = WIND.at_time(t);
        for h in [0.05, 0.3, 1.0, 4.0] {
            let p = Vec3::new(t % 3.0, h, -t % 5.0);
            let d = f.sway(Vec3::new(p.x, 0.0, p.z), p, SWAY_STEPS);
            assert!(d.dot(d).sqrt() <= f.reach(h) + 1e-5, "t {t} h {h}: {d:?}");
        }
    }
}

#[test]
fn gusts_scroll_with_the_wind() {
    let (a, b) = (WIND.at_time(0.0), WIND.at_time(1.0));
    let mut seen = (f32::MAX, f32::MIN);
    for i in 0..200 {
        let (x, z) = (i as f32 * 0.37 - 30.0, i as f32 * 0.11);
        let g = a.gust_at(x, z);
        seen = (seen.0.min(g), seen.1.max(g));
        // One second later the same gust is 2 m down the wind.
        let later = b.gust_at(x + a.dir.x * 2.0, z + a.dir.y * 2.0);
        assert!((g - later).abs() < 1e-3, "{g} {later}");
    }
    assert!(seen.0 >= 0.2 - 1e-6 && seen.1 <= 1.8 + 1e-6, "{seen:?}");
    assert!(seen.1 - seen.0 > 0.5, "it gusts: {seen:?}");
    // What a flag samples.
    let push = WIND.at(2.0, 3.0, 0.5);
    let f = WIND.at_time(0.5);
    let k = 0.4 * f.gust_at(2.0, 3.0);
    assert_eq!(push, Vec2::new(f.dir.x * k, f.dir.y * k));
}

#[test]
fn the_same_numbers_on_every_host() {
    let f = WIND.at_time(12.5);
    let d = f.sway(Vec3::new(3.0, 0.0, -7.0), Vec3::new(3.1, 0.8, -7.0), 9);
    assert_eq!(
        [d.x.to_bits(), d.y.to_bits(), d.z.to_bits()],
        [1035620418, 3158264006, 1041223345],
        "{d:?}"
    );
}
