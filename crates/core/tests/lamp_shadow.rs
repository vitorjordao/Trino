//! `trino_core::lamp_shadow` (issue #265, ADR 0084): the map's geometry
//! and its lookup, against rays and planes worked out here.

use trino_core::lamp_shadow::{GUARD, LampMap, MAX_FACES};
use trino_core::lit::{LinearLight, LinearScene, LinearSurface, shade_linear, shade_linear_lamps};
use trino_core::{Color, LightShadow, LocalLight, Rng, Vec3};

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn lamp() -> LocalLight {
    LocalLight::point(v(1.0, 2.0, -3.0), Color::WHITE, 8.0)
}

fn unit(rng: &mut Rng) -> Vec3 {
    loop {
        let d = v(
            rng.range_f32(-1.0, 1.0),
            rng.range_f32(-1.0, 1.0),
            rng.range_f32(-1.0, 1.0),
        );
        if (0.05..1.0).contains(&d.dot(d)) {
            return d.normalized();
        }
    }
}

/// The map's depth at a texel's middle of a plane `n · (p − lamp) = −c`.
fn plane(map: &LampMap, n: Vec3, c: f32) -> impl Fn(usize, i32, i32) -> f32 {
    let map = *map;
    move |face, x, y| {
        let f = &map.faces[face];
        let at = |t: i32| ((t as f32 + 0.5) / map.size as f32 * 2.0 - 1.0) * map.tan;
        let ray = f.forward + f.right * at(x) - f.up * at(y);
        let along = -n.dot(ray);
        if along <= 0.0 {
            1.0
        } else {
            map.depth(c / along).min(1.0)
        }
    }
}

/// A flat surface never shadows itself, whatever its slope, its distance,
/// the face it falls on, the softness and the size of the map; and a sheet
/// a little in front of it shadows all of it.
#[test]
fn a_plane_is_lit_and_what_is_behind_a_plane_is_not() {
    let mut rng = Rng::new(7);
    for i in 0..4000 {
        let size = [256, 512, 1024][i % 3];
        let taps = [2, 3, 4][i % 3];
        let softness = (rng.next_u32() & 255) as u8;
        let shadow = LightShadow::of(&lamp()).with_softness(softness).checked();
        let map = LampMap::new(&shadow.unwrap(), size, taps);
        let (n, ray) = (unit(&mut rng), unit(&mut rng));
        let ndl = -n.dot(ray);
        if ndl < 0.02 {
            continue;
        }
        let pos = map.pos + ray * rng.range_f32(0.5, 6.0);
        let c = -n.dot(pos - map.pos);
        assert_eq!(
            map.visibility(pos, n, &plane(&map, n, c)),
            1.0,
            "{i}: {n:?} {ray:?}"
        );
        // (Seen edge-on, a sheet this close is within the texels' reach.)
        if ndl > 0.5 {
            assert_eq!(map.visibility(pos, n, &plane(&map, n, c * 0.7)), 0.0, "{i}");
        }
    }
}

/// The six faces share the directions out, each with its guard, and a
/// face's matrix puts what it sees inside it.
#[test]
fn every_direction_has_a_face() {
    let map = LampMap::new(&LightShadow::of(&lamp()).checked().unwrap(), 256, 2);
    assert_eq!((map.count, map.near, map.far), (MAX_FACES, 0.125, 8.0));
    assert_eq!((map.depth(map.near), map.depth(map.far)), (0.0, 1.0));
    let mut rng = Rng::new(3);
    let mut seen = [0; MAX_FACES];
    let inner = 1.0 - 2.0 * GUARD / 256.0;
    for _ in 0..2000 {
        let d = unit(&mut rng);
        let i = map.face(d);
        seen[i] += 1;
        let q = map.matrix(i).transform_point(map.pos + d * 2.0);
        assert!(q.z > 1.1, "{d:?} is behind its face");
        assert!((q.x / q.z).abs() < inner + 1e-3 && (q.y / q.z).abs() < inner + 1e-3);
        assert!(map.sees(i, map.pos + d * 2.0, 0.0));
        assert!(!map.sees(i, map.pos - d * 2.0, 0.5));
        assert!(!map.sees(i, map.pos + d * 9.0, 0.5), "out of reach");
        assert!(map.sees(i, map.pos + d * 9.0, 1.5));
    }
    assert!(seen.iter().all(|n| *n > 200), "{seen:?}");
}

/// A spot has one face around its cone; one wider than 60 degrees, six.
#[test]
fn a_spot_takes_one_face_around_its_cone() {
    let axis = v(0.3, -0.8, 0.2);
    let spot = |outer| {
        let l = LocalLight::spot(v(0.0, 4.0, 0.0), axis, 0.1, outer, Color::WHITE, 9.0);
        LampMap::new(&LightShadow::of(&l).checked().unwrap(), 512, 3)
    };
    let map = spot(0.6);
    assert_eq!(map.count, 1);
    let f = map.faces[0];
    // Every point on the cone's rim falls inside the face, past no guard.
    for k in 0..32 {
        let a = k as f32 * 0.196;
        let rim = f.forward + (f.right * a.cos() + f.up * a.sin()) * 0.6f32.tan();
        assert_eq!(map.face(rim), 0);
        let q = map.matrix(0).transform_point(map.pos + rim * 3.0);
        let r = (q.x * q.x + q.y * q.y).sqrt() / q.z;
        assert!((r - (1.0 - 2.0 * GUARD / 512.0)).abs() < 0.01, "{r}");
    }
    assert_eq!(spot(1.2).count, 6);
}

/// Strength, bias and near do what they say; a mark that shows nothing is
/// no mark.
#[test]
fn a_mark_is_checked() {
    let m = LightShadow::of(&lamp());
    let ok = m
        .with_strength(3.0)
        .with_bias(-1.0)
        .with_near(99.0)
        .checked();
    let ok = ok.unwrap();
    assert_eq!((ok.strength, ok.bias, ok.near), (1.0, 0.0, 4.0));
    assert!(ok.is_of(&lamp().with_intensity(9.0)));
    let mut other = lamp();
    other.pos.x += 0.5;
    assert!(!m.is_of(&other));
    let mut bad = [m; 4];
    bad[0].strength = 0.0;
    bad[1].strength = f32::NAN;
    bad[2].radius = 0.0;
    bad[3].pos.y = f32::INFINITY;
    assert!(bad.iter().all(|m| m.checked().is_none()));

    // A sheet 0.5 in front of the surface, straight under the lamp.
    let see = |shadow: LightShadow| {
        let map = LampMap::new(&shadow.checked().unwrap(), 512, 3);
        let up = v(0.0, 1.0, 0.0);
        map.visibility(map.pos - up * 3.0, up, &plane(&map, up, 2.5))
    };
    assert_eq!(see(m), 0.0);
    assert!((see(m.with_strength(0.7)) - 0.3).abs() < 1e-6);
    assert_eq!(see(m.with_bias(0.4)), 0.0);
    assert_eq!(see(m.with_bias(0.6)), 1.0);
}

/// The shadow scales its own lamp, diffuse and highlight alike, and no
/// other light.
#[test]
fn it_scales_its_own_lamp() {
    let lamps = [
        lamp(),
        LocalLight::point(v(0.0, 3.0, 0.0), Color::rgb(90, 200, 40), 6.0),
    ];
    let linear = LinearLight::DEFAULT;
    let shade = |lamps: &[LocalLight], visible: &dyn Fn(usize) -> f32| {
        let scene = LinearScene {
            linear: &linear,
            sun_dir: v(0.0, -1.0, 0.0),
            locals: lamps,
            wetness: 0.0,
            eye: v(0.0, 2.0, -4.0),
        };
        let s = LinearSurface {
            pos: v(0.5, 0.0, -1.0),
            normal: v(0.0, 1.0, 0.0),
            albedo: v(0.5, 0.6, 0.7),
            emissive: Vec3::ZERO,
            gloss: 0.6,
            metal: 0.3,
        };
        shade_linear_lamps(&s, &scene, 1.0, visible)
    };
    let all = shade(&lamps, &|_| 1.0);
    let without = shade(&lamps[1..], &|_| 1.0);
    let some = shade(&lamps, &|i| if i == 0 { 0.3 } else { 1.0 });
    let want = without + (all - without) * 0.3;
    let off = some - want;
    assert!((all - without).x > 0.01 && off.dot(off) < 1e-10, "{off:?}");
    let _ = shade_linear;
}

/// A face sees every sphere some point of which it shows, wherever the
/// sphere's middle is: past the lamp's reach, behind it, off the face.
#[test]
fn a_face_sees_a_caster_by_its_whole_sphere() {
    let mut rng = Rng::new(11);
    let spot = LocalLight::spot(
        v(1.0, 2.0, -3.0),
        v(0.3, -1.0, 0.4),
        0.3,
        0.5,
        Color::WHITE,
        8.0,
    );
    let (mut far, mut behind, mut beside) = (0, 0, 0);
    for lamp in [lamp(), spot] {
        let map = LampMap::new(&LightShadow::of(&lamp).checked().unwrap(), 512, 3);
        for _ in 0..4000 {
            // A point the face shows, then a sphere that reaches it.
            let i = (rng.next_u32() as usize) % map.count;
            let f = &map.faces[i];
            let z = rng.range_f32(map.near, 4.5);
            let (x, y) = (
                rng.range_f32(-0.98, 0.98) * map.tan * z,
                rng.range_f32(-0.98, 0.98) * map.tan * z,
            );
            let shown = map.pos + f.forward * z + f.right * x + f.up * y;
            let d = shown - map.pos;
            if d.dot(d) > map.far * map.far {
                continue;
            }
            let radius = rng.range_f32(0.1, 20.0);
            let center = shown + unit(&mut rng) * (radius * 0.99);
            assert!(map.sees(i, center, radius), "{i}: {center:?}, {radius}");
            let d = center - map.pos;
            far += (d.dot(d) > map.far * map.far) as u32;
            behind += (d.dot(f.forward) < 0.0) as u32;
            beside += (d.dot(f.right).abs() > d.dot(f.forward) * map.tan) as u32;
        }
    }
    assert!(far > 500 && behind > 500 && beside > 500);
}

/// Where the lamp gives nothing the map isn't read: past its reach, on a
/// face turned away, before its near plane, outside a spot's cone. Just
/// inside each of those, what blocks still blocks.
#[test]
fn the_map_is_read_only_where_the_lamp_reaches() {
    let axis = v(0.0, 0.0, 1.0);
    let spot = LocalLight::spot(Vec3::ZERO, axis, 0.3, 0.5, Color::WHITE, 8.0);
    for l in [LocalLight::point(Vec3::ZERO, Color::WHITE, 8.0), spot] {
        let map = LampMap::new(&LightShadow::of(&l).checked().unwrap(), 512, 3);
        let reads = std::cell::Cell::new(0);
        let blocked = |_: usize, _: i32, _: i32| {
            reads.set(reads.get() + 1);
            0.0
        };
        let ask = |pos: Vec3, n: Vec3| {
            reads.set(0);
            (map.visibility(pos, n, &blocked), reads.get() > 0)
        };
        let to = axis * -1.0;
        assert_eq!(ask(axis * 7.99, to), (0.0, true));
        assert_eq!(ask(axis * 8.0, to), (1.0, false), "past its reach");
        // The reach is a sphere's, not the face's depth.
        let slant = |d: f32| v(0.4f32.sin(), 0.0, 0.4f32.cos()) * d;
        assert_eq!(ask(slant(7.99), to), (0.0, true));
        assert_eq!(ask(slant(8.01), to), (1.0, false));
        assert_eq!(ask(axis * 3.0, axis), (1.0, false), "turned away");
        assert_eq!(ask(axis * map.near * 0.99, to), (1.0, false), "too near");
        if map.count == 1 {
            let at = |a: f32| v(a.sin(), 0.0, a.cos()) * 4.0;
            assert_eq!(ask(at(0.49), to), (0.0, true));
            assert_eq!(ask(at(0.53), to), (1.0, false), "out of the cone");
            assert_eq!(ask(at(3.0), axis), (1.0, false), "behind the spot");
        }
    }
}
