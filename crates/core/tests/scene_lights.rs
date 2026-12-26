//! The lights of a scene (issue #176, ADR 0088) through the public API: what
//! a record keeps, where a light is when its entity moves, and which lights
//! `LightPicker` gives a frame, along a camera's whole path.

use trino_core::math3d::{cos, sin};
use trino_core::scene_light::SCENE_LIGHT_BYTES;
use trino_core::{
    Camera3, Caps, Color, Entity, EntityStore, LampShadow, LightKind, LightPicker, LightSource,
    LightView, LocalLight, Mat34, SceneLight, SceneLights, Vec2, Vec3,
};

const SCREEN: Vec2 = Vec2::new(640.0, 480.0);
const DT: f32 = 1.0 / 60.0;

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn len(v: Vec3) -> f32 {
    v.dot(v).sqrt()
}

fn source(id: u32, at: Vec3) -> LightSource {
    LightSource {
        id,
        light: LocalLight::point(at, Color::WHITE, 5.0),
        shadow: LampShadow::NONE,
        hidden: false,
    }
}

/// Twenty lamps, two by two along +Z, a little unequal.
fn avenue() -> Vec<LightSource> {
    (0..20u32)
        .map(|i| {
            let side = if i % 2 == 0 { -2.4 } else { 2.4 };
            let mut s = source(i, v(side, 2.0, (i / 2) as f32 * 2.6));
            s.light.intensity = 1.0 + (i % 3) as f32 * 0.05;
            s
        })
        .collect()
}

/// A walk down the avenue and back, looking around, with the hand's shake
/// that makes a plain sort swap two lamps every other frame.
fn path() -> Vec<Camera3> {
    (0..900)
        .map(|f| {
            let t = f as f32 / 900.0;
            let z = -5.0 + 20.0 * sin(t * core::f32::consts::PI);
            let shake = if f % 2 == 0 { 0.03 } else { -0.03 };
            let turn = sin(t * 12.0) * 0.5;
            let eye = v(shake, 1.7, z + shake);
            Camera3 {
                eye,
                target: eye + v(sin(turn), 0.0, cos(turn)),
                ..Camera3::DEFAULT
            }
        })
        .collect()
}

fn ids(p: &LightPicker) -> Vec<u32> {
    let mut v: Vec<u32> = p.ids().collect();
    v.sort_unstable();
    v
}

fn picked(caps: &Caps, camera: &Camera3, sources: &[LightSource]) -> LightPicker {
    let mut p = LightPicker::new();
    let view = LightView::new(camera, SCREEN);
    p.pick(&view, caps, f32::INFINITY, sources.iter().copied());
    p
}

/// What the eye would get by sorting every frame.
fn sorted(caps: &Caps, camera: &Camera3, sources: &[LightSource]) -> Vec<u32> {
    let view = LightView::new(camera, SCREEN);
    let mut all: Vec<_> = sources
        .iter()
        .map(|s| (view.shows(s), view.weight(s), s.id))
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    let mut ids: Vec<u32> = all[..caps.max_local_lights as usize]
        .iter()
        .map(|a| a.2)
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
fn a_record_keeps_every_field() {
    let spot = SceneLight {
        node: 70_001,
        light: LocalLight {
            kind: LightKind::Spot {
                dir: v(0.0, 0.0, 1.0),
                inner: 0.25,
                outer: 0.5,
            },
            pos: Vec3::ZERO,
            color: Color::rgba(1, 2, 3, 4),
            intensity: 2.5,
            radius: 7.25,
        },
        shadow: LampShadow {
            strength: 0.7,
            bias: 0.01,
            softness: 200,
            near: 0.3,
        },
    };
    let point = SceneLight {
        node: 3,
        light: LocalLight::point(Vec3::ZERO, Color::rgb(9, 8, 7), 4.0),
        shadow: LampShadow::NONE,
    };
    for l in [spot, point] {
        assert_eq!(SceneLight::from_bytes(&l.to_bytes()), l);
    }
    let packed: Vec<u8> = [point, spot].iter().flat_map(|l| l.to_bytes()).collect();
    assert_eq!(packed.len(), 2 * SCENE_LIGHT_BYTES);
    let packed = SceneLights::Packed(packed.leak());
    let list = SceneLights::List(vec![point, spot].leak());
    assert_eq!(
        packed.iter().collect::<Vec<_>>(),
        list.iter().collect::<Vec<_>>()
    );
    for l in [packed, list] {
        assert_eq!(
            (l.of(0), l.of(1), l.of(2), l.of(3)),
            (None, Some(point), Some(spot), None)
        );
    }
}

#[test]
fn a_light_follows_its_entity_and_points_along_its_z() {
    let lamp = SceneLight {
        node: 0,
        light: LocalLight::spot(Vec3::ZERO, v(0.0, 0.0, 1.0), 0.2, 0.4, Color::WHITE, 6.0),
        shadow: LampShadow::NONE,
    };
    // A quarter turn about X that sends +Z down, and a scale of 3.
    let m = Mat34 {
        m: [
            [3.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, -3.0, 5.0],
            [0.0, 3.0, 0.0, -2.0],
        ],
    };
    let at = lamp.at(&m);
    assert_eq!(at.pos, v(1.0, 5.0, -2.0));
    let LightKind::Spot { dir, inner, outer } = at.kind else {
        panic!("still a spot")
    };
    assert!(len(dir - v(0.0, -1.0, 0.0)) < 1e-3, "{dir:?}");
    assert_eq!((inner, outer), (0.2, 0.4));
    assert_eq!(at.radius, 6.0, "the reach is the world's");
}

/// The acceptance's twenty lights: 8 on the PC and the Web, 4 on the 3DS, 2
/// on the N64, the most relevant ones. Which those are is worked out by hand:
/// from the start of the path a pair of the avenue is 5.5, 7.9, 10.5, 13.0 m
/// away.. and weighs about 0.45, 0.28, 0.19, 0.13 times its intensity; lamp 13,
/// 20.7 m away, eight times as strong as the others, weighs 0.44; lamp 0 is in
/// a cell the camera doesn't see, and the nearest of all.
#[test]
fn twenty_lights_give_each_target_its_best() {
    let (mut lamps, camera) = (avenue(), path()[0]);
    lamps[13].light.intensity = 8.0;
    lamps[0].hidden = true;
    let pc: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 13];
    for (caps, want) in [
        (Caps::PC, pc),
        (Caps::WEB, pc),
        (Caps::N3DS, &[1, 2, 3, 13]),
        (Caps::N64, &[1, 13]),
        (Caps::N64_EXPANDED, &[1, 13]),
    ] {
        let p = picked(&caps, &camera, &lamps);
        assert_eq!(p.lights().len(), want.len());
        assert_eq!(ids(&p), want);
        for l in p.lights() {
            assert_eq!(lamps.iter().filter(|s| s.light == *l).count(), 1);
        }
    }
}

/// A light's weight, in numbers: strength x brightness (2 red, 5 green, 1 blue
/// of 8) x r^2 / (d^2 + r^2).
#[test]
fn a_weight_is_its_strength_its_color_and_its_distance() {
    let view = LightView::around(Vec3::ZERO);
    let weight = |d: f32, color: Color, intensity: f32, radius: f32| {
        let light = LocalLight::point(v(d, 0.0, 0.0), color, radius).with_intensity(intensity);
        view.weight(&LightSource {
            light,
            ..source(0, Vec3::ZERO)
        })
    };
    for (got, want) in [
        (weight(0.0, Color::WHITE, 1.0, 5.0), 1.0),
        (weight(5.0, Color::WHITE, 1.0, 5.0), 0.5),
        (weight(15.0, Color::WHITE, 1.0, 5.0), 0.1),
        (weight(10.0, Color::WHITE, 3.0, 10.0), 1.5),
        (weight(0.0, Color::rgb(255, 0, 0), 1.0, 5.0), 0.25),
        (weight(0.0, Color::rgb(0, 255, 0), 1.0, 5.0), 0.625),
        (weight(0.0, Color::rgb(0, 0, 255), 2.0, 5.0), 0.25),
    ] {
        assert!((got - want).abs() < 1e-5, "{got} not {want}");
    }
}

/// The order the lights are offered in decides nothing, even among equals.
#[test]
fn the_order_of_the_scene_does_not_matter() {
    let camera = path()[0];
    let mut lamps = avenue();
    for l in &mut lamps {
        l.light.intensity = 1.0;
        // Mirrored pairs weigh the same from the middle.
        l.light.pos.z = 6.0;
    }
    let want = ids(&picked(
        &Caps::N3DS,
        &Camera3 {
            eye: v(0.0, 1.7, -5.0),
            ..camera
        },
        &lamps,
    ));
    for turn in 1..lamps.len() {
        lamps.rotate_left(turn);
        let eye = Camera3 {
            eye: v(0.0, 1.7, -5.0),
            ..camera
        };
        assert_eq!(ids(&picked(&Caps::N3DS, &eye, &lamps)), want);
    }
}

/// Along the whole path no lamp goes off and comes back within half a second,
/// none jumps in brightness but where there was room for it, and none keeps
/// its place in the list only sometimes. A plain sort fails all of it.
#[test]
fn no_lamp_flickers_along_the_camera_path() {
    let lamps = avenue();
    for caps in [Caps::PC, Caps::N3DS, Caps::N64] {
        let cap = caps.max_local_lights as usize;
        let mut p = LightPicker::new();
        let mut plain: Vec<Vec<u32>> = Vec::new();
        let mut frames: Vec<Vec<(u32, f32)>> = Vec::new();
        for camera in path() {
            let view = LightView::new(&camera, SCREEN);
            p.pick(&view, &caps, DT, lamps.iter().copied());
            frames.push(
                p.ids()
                    .zip(p.lights())
                    .map(|(id, l)| (id, l.intensity / lamps[id as usize].light.intensity))
                    .collect(),
            );
            plain.push(sorted(&caps, &camera, &lamps));
        }
        let mut changes = 0;
        for id in 0..lamps.len() as u32 {
            let level = |f: &Vec<(u32, f32)>| f.iter().find(|a| a.0 == id).map_or(0.0, |a| a.1);
            let mut left: Option<usize> = None;
            for (i, w) in frames.windows(2).enumerate() {
                let (a, b) = (level(&w[0]), level(&w[1]));
                // A fifth of a second at 60 fps, 12 steps.
                assert!((a - b).abs() < 0.1, "lamp {id} jumps {a} -> {b} at {i}");
                if a > 0.0 && b == 0.0 {
                    left = Some(i);
                    changes += 1;
                }
                if a == 0.0 && b > 0.0 {
                    changes += 1;
                    let gap = left.map_or(usize::MAX, |l| i - l);
                    assert!(gap > 30, "lamp {id} is back after {gap} frames");
                }
            }
        }
        for f in &frames {
            assert!(f.len() <= cap && f.len() + 1 >= cap, "{} of {cap}", f.len());
        }
        // The path does change the lamps, and the shake would.
        assert!(changes >= 6, "{changes} changes");
        let flips = plain
            .windows(3)
            .filter(|w| w[0] == w[2] && w[0] != w[1])
            .count();
        assert!(flips > 10, "the path has no shake to resist: {flips}");
        // At the end it holds what matters: within the margin of the best.
        let last = LightView::new(path().last().unwrap(), SCREEN);
        for _ in 0..60 {
            p.pick(&last, &caps, DT, lamps.iter().copied());
        }
        let weight = |id: u32| last.weight(&lamps[id as usize]);
        let shows = |id: &u32| last.shows(&lamps[*id as usize]);
        let least = p.ids().filter(shows).map(weight).fold(f32::MAX, f32::min);
        let out = |s: &&LightSource| !p.ids().any(|i| i == s.id) && last.shows(s);
        for s in lamps.iter().filter(out) {
            assert!(p.ids().all(|id| shows(&id)), "one out of the picture stays");
            assert!(last.weight(s) <= least * p.margin * 1.001);
        }
    }
}

/// Between two lamps, the one that has the place keeps it while the other
/// matters only a little more, and gives it up when it matters much more.
#[test]
fn a_lamp_keeps_its_place_by_the_margin() {
    let caps = Caps {
        max_local_lights: 1,
        ..Caps::N64
    };
    let lamps = [source(1, v(-2.0, 0.0, 0.0)), source(2, v(2.0, 0.0, 0.0))];
    let mut p = LightPicker::new();
    let mut at = |x: f32| {
        let view = LightView::around(v(x, 0.0, 0.0));
        p.pick(&view, &caps, f32::INFINITY, lamps.into_iter());
        p.ids().collect::<Vec<_>>()
    };
    let swing = |f: i32| if f % 2 == 0 { -0.5 } else { 0.5 };
    for f in 0..20 {
        assert_eq!(at(swing(f)), [1], "frame {f}");
    }
    at(2.0);
    for f in 0..20 {
        assert_eq!(at(swing(f)), [2], "frame {f}");
    }
}

/// One lamp takes another's place: the old one fades out in place, then the
/// new one fades in there, and the others don't move in the list.
#[test]
fn a_handover_fades_out_then_in() {
    let mut p = LightPicker::new();
    let caps = Caps::N64;
    let lamps = [
        source(1, v(0.0, 0.0, 0.0)),
        source(2, v(10.0, 0.0, 0.0)),
        source(3, v(30.0, 0.0, 0.0)),
    ];
    let mut at = |x: f32, dt: f32| {
        p.pick(
            &LightView::around(v(x, 0.0, 0.0)),
            &caps,
            dt,
            lamps.into_iter(),
        );
        p.ids()
            .zip(p.lights().iter().map(|l| l.intensity))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        at(0.0, DT),
        [(1, 1.0), (2, 1.0)],
        "full at once: there was room"
    );
    let near = |got: Vec<(u32, f32)>, want: [(u32, f32); 2]| {
        assert_eq!(got.len(), 2, "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                g.0 == w.0 && (g.1 - w.1).abs() < 1e-4,
                "{got:?} not {want:?}"
            );
        }
    };
    near(at(25.0, 0.05), [(1, 0.75), (2, 1.0)]);
    near(at(25.0, 0.1), [(1, 0.25), (2, 1.0)]);
    // Back before it is over: it climbs again, from where it was.
    near(at(0.0, 0.05), [(1, 0.5), (2, 1.0)]);
    near(at(25.0, 0.05), [(1, 0.25), (2, 1.0)]);
    near(at(25.0, 0.05), [(3, 0.25), (2, 1.0)]);
    near(at(25.0, 0.1), [(3, 0.75), (2, 1.0)]);
    near(at(25.0, 0.1), [(3, 1.0), (2, 1.0)]);
    // A still picture skips it all.
    near(at(0.0, f32::INFINITY), [(1, 1.0), (2, 1.0)]);
}

/// A lamp's entity that is despawned or hidden is dark in the same frame,
/// and one born in its slot is another light.
#[test]
fn a_light_vanishes_with_its_entity() {
    let lights = SceneLights::List(
        vec![
            SceneLight {
                node: 0,
                light: LocalLight::point(Vec3::ZERO, Color::WHITE, 5.0),
                shadow: LampShadow::NONE,
            };
            2
        ]
        .leak(),
    );
    let mut world: EntityStore<8> = EntityStore::new();
    let mut spawn = |light: u16, x: f32| {
        let e = Entity {
            light,
            matrix: Mat34 {
                m: [
                    [1.0, 0.0, 0.0, x],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
            },
            ..Entity::EMPTY
        };
        world.spawn(e).unwrap()
    };
    let (a, b, _) = (spawn(1, 0.0), spawn(2, 1.0), spawn(0, 2.0));
    let mut p = LightPicker::new();
    let mut lit = |world: &EntityStore<8>| {
        let view = LightView::around(Vec3::ZERO);
        p.pick(&view, &Caps::PC, DT, world.light_sources(lights, u64::MAX));
        p.lights().iter().map(|l| l.pos.x).collect::<Vec<_>>()
    };
    assert_eq!(
        lit(&world),
        [0.0, 1.0],
        "two lamps, and an entity without one"
    );
    world.get_mut(b).unwrap().matrix.m[0][3] = 1.5;
    assert_eq!(lit(&world), [0.0, 1.5], "it follows");
    world.get_mut(b).unwrap().visible = false;
    assert_eq!(lit(&world), [0.0]);
    world.get_mut(b).unwrap().visible = true;
    let ids: Vec<u32> = world
        .light_sources(lights, u64::MAX)
        .map(|s| s.id)
        .collect();
    assert!(world.despawn(a));
    assert_eq!(lit(&world), [1.5]);
    let born = Entity {
        light: 1,
        ..Entity::EMPTY
    };
    world.spawn(born).unwrap();
    let now: Vec<u32> = world
        .light_sources(lights, u64::MAX)
        .map(|s| s.id)
        .collect();
    assert_eq!(now[0] & 0xFFFF, ids[0] & 0xFFFF, "the same slot");
    assert!(
        now.iter().filter(|i| ids.contains(i)).count() == 1,
        "{ids:?} {now:?}"
    );
}

/// The nearest lamps behind the camera don't take the places of those the
/// picture shows.
#[test]
fn a_light_out_of_the_picture_ranks_after_the_ones_in_it() {
    let camera = Camera3 {
        eye: Vec3::ZERO,
        target: v(0.0, 0.0, 1.0),
        ..Camera3::DEFAULT
    };
    let mut lamps = vec![
        source(0, v(0.0, 0.0, -6.0)),
        source(1, v(0.0, 0.0, -7.0)),
        source(2, v(0.0, 0.0, 9.0)),
        source(3, v(1.0, 0.0, 9.0)),
    ];
    assert_eq!(ids(&picked(&Caps::N64, &camera, &lamps)), [2, 3]);
    // Its reach enters the picture: it counts again.
    lamps[0].light.pos.z = -2.0;
    assert_eq!(ids(&picked(&Caps::N64, &camera, &lamps)), [0, 2]);
    // In a cell the camera doesn't see, not.
    lamps[0].hidden = true;
    assert_eq!(ids(&picked(&Caps::N64, &camera, &lamps)), [2, 3]);
}

/// However near a lamp out of the picture is, and even when it is the one
/// held, every lamp that shows goes before it: at 16 and 25 m, where the
/// weights cross.
#[test]
fn no_light_out_of_the_picture_takes_the_place_of_one_far_in_it() {
    let camera = Camera3 {
        eye: Vec3::ZERO,
        target: v(0.0, 0.0, 1.0),
        ..Camera3::DEFAULT
    };
    let one = Caps {
        max_local_lights: 1,
        ..Caps::N64
    };
    let hidden = LightSource {
        hidden: true,
        ..source(0, v(0.0, 0.0, 1.0))
    };
    // Its reach (5 m) ends just behind the eye.
    let behind = source(1, v(0.0, 0.0, -5.1));
    let view = LightView::new(&camera, SCREEN);
    for near in [hidden, behind] {
        for far in [16.0, 25.0] {
            let lamps = [near, source(2, v(0.0, 0.0, far))];
            // (A tenth of the near one's weight is the far one's, or more, but
            // for the lamp behind at 16 m.)
            assert!(view.weight(&lamps[0]) > 5.0 * view.weight(&lamps[1]));
            assert_eq!(ids(&picked(&one, &camera, &lamps)), [2], "{far} m");
            assert_eq!(
                ids(&picked(&Caps::N64, &camera, &lamps)),
                [near.id, 2],
                "with room it stays"
            );
            // The near one had the place: the margin doesn't keep it.
            let mut p = LightPicker::new();
            p.pick(&view, &one, DT, lamps[..1].iter().copied());
            assert_eq!(ids(&p), [near.id]);
            for _ in 0..13 {
                p.pick(&view, &one, DT, lamps.iter().copied());
            }
            assert_eq!(ids(&p), [2], "{far} m");
        }
    }
}

/// A flash that borrows a place, 8 to 7 to 8 (and to 5, and back): only the
/// weakest leave, faded, at the end of the list; the others never change; what
/// comes back fades in.
#[test]
fn changing_the_limit_moves_only_the_weakest_lamps() {
    let lamps: Vec<LightSource> = (0..8)
        .map(|i| source(i, v(i as f32 * 2.0, 0.0, 0.0)))
        .collect();
    let view = LightView::around(Vec3::ZERO);
    for (low, gone) in [(7usize, 1u32), (5, 3)] {
        let mut p = LightPicker::new();
        let mut last = [1.0f32; 8];
        let mut frame = |cap: usize, steps: usize| {
            for _ in 0..steps {
                let caps = Caps {
                    max_local_lights: cap as u8,
                    ..Caps::PC
                };
                p.pick(&view, &caps, DT, lamps.iter().copied());
                let mut now = [0.0f32; 8];
                for (id, l) in p.ids().zip(p.lights()) {
                    now[id as usize] = l.intensity;
                }
                for (id, (a, b)) in last.iter().zip(now).enumerate() {
                    assert!((a - b).abs() < 0.1, "lamp {id} jumps {a} -> {b}");
                    assert!(id < 8 - gone as usize || b <= 1.0);
                    assert!(id >= 8 - gone as usize || b == 1.0, "lamp {id} moved: {b}");
                }
                // A renderer that takes `cap` keeps the ones that stay.
                let head: Vec<u32> = p.ids().take(low).collect();
                assert!(head.iter().all(|id| *id < low as u32), "{head:?}");
                last = now;
            }
            (p.lights().len(), last)
        };
        assert_eq!(frame(8, 1), (8, [1.0; 8]));
        // Half way out, and back: it climbs from where it was.
        let (n, half) = frame(low, 6);
        assert!(n == 8 && (half[7] - 0.5).abs() < 0.01, "{half:?}");
        let (_, up) = frame(8, 1);
        assert!(up[7] > half[7] && up[7] < 0.65, "{up:?}");
        frame(8, 12);
        // All the way out, then in again.
        let (n, out) = frame(low, 14);
        assert_eq!((n, out[7]), (low, 0.0));
        let (n, back) = frame(8, 1);
        assert!(n == 8 && back[7] > 0.0 && back[7] < 0.1, "{back:?}");
        assert_eq!(frame(8, 13), (8, [1.0; 8]));
    }
}

/// Marked lamps when the game takes a map for itself and gives it back.
#[test]
fn changing_the_limit_of_maps_fades_the_weakest_shadow() {
    let lamps = [0.0, 6.0].map(|x| LightSource {
        shadow: LampShadow {
            strength: 1.0,
            ..LampShadow::NONE
        },
        ..source(x as u32, v(x, 0.0, 0.0))
    });
    let mut p = LightPicker::new();
    let mut frame = |maps: u8| {
        let caps = Caps {
            max_shadowed_lights: maps,
            ..Caps::PC
        };
        let view = LightView::around(Vec3::ZERO);
        p.pick(&view, &caps, 0.05, lamps.into_iter());
        assert_eq!(p.lights().len(), 2, "the lamps stay lit");
        p.shadows()
            .map(|s| (s.pos.x, (s.strength * 100.0).round() as i32))
            .collect::<Vec<_>>()
    };
    assert_eq!(frame(2), [(0.0, 100), (6.0, 100)]);
    assert_eq!(frame(1), [(0.0, 100), (6.0, 75)]);
    assert_eq!(frame(1), [(0.0, 100), (6.0, 50)]);
    assert_eq!(frame(2).len(), 2);
    for _ in 0..5 {
        frame(1);
    }
    assert_eq!(frame(1), [(0.0, 100)]);
    assert_eq!(frame(2), [(0.0, 100), (6.0, 25)]);
    assert_eq!(frame(0), [], "a target without maps marks none");
}

/// A cut of the camera: `clear`, and the new place is lit at once.
#[test]
fn a_cleared_picker_starts_at_full_strength() {
    let lamps = avenue();
    let mut p = LightPicker::new();
    for cap in [2, 1] {
        let caps = Caps {
            max_local_lights: cap,
            ..Caps::N64
        };
        for z in [0.0, 23.0] {
            p.clear();
            let view = LightView::around(v(0.0, 2.0, z));
            p.pick(&view, &caps, DT, lamps.iter().copied());
            assert_eq!(p.lights().len(), cap as usize);
            for (id, l) in p.ids().zip(p.lights()) {
                assert_eq!(*l, lamps[id as usize].light);
            }
        }
    }
}

/// `sees` never says no to a light that reaches a point in the picture.
#[test]
fn no_light_in_the_picture_is_taken_for_outside() {
    let camera = Camera3 {
        eye: v(1.0, 2.0, 3.0),
        target: v(4.0, 1.0, 9.0),
        ..Camera3::DEFAULT
    };
    let view = LightView::new(&camera, SCREEN);
    let mut out = 0;
    for i in 0..4000 {
        let f = |k: u32| ((i * k) % 1009) as f32 / 1009.0 * 40.0 - 20.0;
        let (at, r) = (v(f(17), f(131), f(577)), 0.5 + (i % 7) as f32);
        // Points of its sphere, on the picture?
        let touches = (0..200).any(|j| {
            let g = |k: u32| ((j * k) % 199) as f32 / 99.5 - 1.0;
            let d = v(g(3), g(71), g(113));
            let p = at + d * (r / len(d).max(1.0));
            camera
                .world_to_screen(p, SCREEN)
                .is_some_and(|s| (0.0..=SCREEN.x).contains(&s.x) && (0.0..=SCREEN.y).contains(&s.y))
        });
        let sees = view.sees(at, r);
        assert!(sees || !touches, "a light at {at:?} reaching {r}");
        out += !sees as u32;
    }
    assert!(out > 1000, "it does leave lights out: {out}");
}

/// The heaviest marked lamps get the maps; a map changes hands only once the
/// shadow it held has faded, and each mark is of a light in the list.
#[test]
fn shadow_maps_go_to_the_heaviest_and_change_hands_faded() {
    let marked = |id, x| LightSource {
        shadow: LampShadow {
            strength: 0.8,
            ..LampShadow::NONE
        },
        ..source(id, v(x, 0.0, 0.0))
    };
    let lamps = [
        marked(0, 0.0),
        marked(1, 6.0),
        marked(2, 12.0),
        source(3, v(5.0, 0.0, 0.0)),
    ];
    let mut p = LightPicker::new();
    let mut last: Vec<(f32, f32)> = Vec::new();
    let mut moved = 0;
    for f in 0..240 {
        let x = f as f32 / 239.0 * 12.0;
        p.pick(
            &LightView::around(v(x, 0.0, 0.0)),
            &Caps::PC,
            DT,
            lamps.into_iter(),
        );
        let marks: Vec<(f32, f32)> = p.shadows().map(|s| (s.pos.x, s.strength)).collect();
        assert!(marks.len() <= Caps::PC.max_shadowed_lights as usize);
        for s in p.shadows() {
            assert_eq!(p.lights().iter().filter(|l| s.is_of(l)).count(), 1);
        }
        for x in [0.0, 6.0, 12.0] {
            let of = |m: &[(f32, f32)]| m.iter().find(|a| a.0 == x).map_or(0.0, |a| a.1);
            let (a, b) = (of(&last), of(&marks));
            assert!(f == 0 || (a - b).abs() < 0.08, "a shadow jumps {a} -> {b}");
            moved += (a > 0.0 && b == 0.0) as u32;
        }
        if f == 0 {
            assert_eq!(marks, [(0.0, 0.8), (6.0, 0.8)]);
        }
        last = marks;
    }
    let mut end: Vec<f32> = last.iter().map(|a| a.0).collect();
    end.sort_by(f32::total_cmp);
    assert_eq!((end, moved), (vec![6.0, 12.0], 1));
    // No maps, no marks.
    p.pick(
        &LightView::around(Vec3::ZERO),
        &Caps::N3DS,
        DT,
        lamps.into_iter(),
    );
    assert_eq!(p.shadows().count(), 0);
}

/// Numbers no light has pick nothing and break nothing.
#[test]
fn a_broken_light_is_left_out() {
    let mut lamps = avenue();
    lamps[0].light.radius = 0.0;
    lamps[1].light.intensity = f32::NAN;
    lamps[2].light.pos.x = f32::INFINITY;
    lamps[3].light.intensity = -4.0;
    let p = picked(&Caps::PC, &path()[0], &lamps);
    assert!(ids(&p).iter().all(|i| *i > 3) && p.lights().len() == 8);
    let mut p = LightPicker::new();
    let view = LightView::around(Vec3::ZERO);
    p.pick(&view, &Caps::N64, f32::NAN, avenue().into_iter());
    p.pick(&view, &Caps::N64, f32::NAN, avenue().into_iter().skip(1));
    assert!(p.lights().len() <= 2);
    p.pick(&view, &Caps::N64, DT, core::iter::empty());
    assert!(p.lights().is_empty());
}
