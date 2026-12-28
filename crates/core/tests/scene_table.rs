//! The effects and the cameras nodes carry (issue #339, ADR 0107): the player
//! of a scene's effects, a system that goes with its entity, the view of a
//! camera node.

use trino_core::particles::{Effect, EffectPlayer, EffectSource, Emitter, ParticleSystem};
use trino_core::scene_table::SceneRecord;
use trino_core::{BlobId, Mat34, SceneCamera, SceneCameras, SceneEffect, SceneEffects, Vec3};

const JET: Effect = Effect {
    emitter: Emitter {
        rate: 60.0,
        life: (0.5, 0.5),
        speed: (2.0, 2.0),
        spread: 0.0,
        ..Emitter::DEFAULT
    },
    max: 16,
};

const DT: f32 = 1.0 / 60.0;

fn at(x: f32) -> Mat34 {
    let one = Vec3::new(1.0, 1.0, 1.0);
    Mat34::from_rotation_scale_translation(Vec3::ZERO, one, Vec3::new(x, 0.0, 0.0))
}

fn source(id: u32, x: f32) -> EffectSource<'static> {
    EffectSource {
        id,
        effect: &JET,
        matrix: at(x),
        playing: true,
    }
}

/// A quarter turn about Z: what pointed up points along -X.
const LAID: Mat34 = Mat34 {
    m: [
        [0.0, -3.0, 0.0, 7.0],
        [3.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 3.0, 0.0],
    ],
};

#[test]
fn an_effect_goes_with_its_entity() {
    let mut s: ParticleSystem<16> = ParticleSystem::from_effect(&JET, 1);
    s.place(&JET, &at(5.0));
    s.burst(1);
    let p = s.particles()[0];
    assert_eq!(p.pos, Vec3::new(5.0, 0.0, 0.0));
    assert!((p.vel.y - 2.0).abs() < 1e-3, "{:?}", p.vel);
    // Turned, and three times as large: the direction turns, the speed stays.
    s.place(&JET, &LAID);
    s.burst(1);
    let p = s.particles()[1];
    assert_eq!(p.pos.x, 7.0);
    assert!((p.vel.x + 2.0).abs() < 1e-3, "{:?}", p.vel);
    assert!(p.vel.y.abs() < 1e-3);
    // The first one stayed where it was born.
    assert_eq!(s.particles()[0].pos.x, 5.0);
    // Flattened to a point, it keeps the effect's own direction.
    s.place(&JET, &Mat34 { m: [[0.0; 4]; 3] });
    assert_eq!(s.emitter.direction, JET.emitter.direction);
}

#[test]
fn a_source_keeps_its_place_and_leaves_its_particles_to_finish() {
    let mut p: EffectPlayer<2, 16> = EffectPlayer::new();
    for _ in 0..6 {
        assert_eq!(p.update(DT, 1.0, [source(4, 0.0), source(9, 3.0)]), 0);
    }
    let count = |p: &mut EffectPlayer<2, 16>, id| p.system_mut(id).map(|s| s.len());
    let (four, nine) = (count(&mut p, 4).unwrap(), count(&mut p, 9).unwrap());
    assert!(four >= 5 && nine >= 5, "{four} {nine}");
    // In another order, the same two; a third finds no room.
    let three = [source(9, 3.0), source(4, 0.0), source(7, 6.0)];
    assert_eq!(p.update(DT, 1.0, three), 1);
    assert!(count(&mut p, 7).is_none());
    assert!(count(&mut p, 4).unwrap() >= four);
    // One is gone: its particles live out, then its place is the third's.
    let left = [source(4, 0.0), source(7, 6.0)];
    assert_eq!(p.update(DT, 1.0, left), 1);
    let rest = count(&mut p, 9).unwrap();
    assert!(rest > 0);
    for _ in 0..40 {
        p.update(DT, 1.0, left);
    }
    assert!(count(&mut p, 9).is_none());
    assert!(count(&mut p, 7).unwrap() > 0);
    p.clear();
    assert!(p.is_empty() && count(&mut p, 4).is_none());
}

#[test]
fn one_that_does_not_play_takes_no_place() {
    let mut p: EffectPlayer<1, 16> = EffectPlayer::default();
    let quiet = EffectSource {
        playing: false,
        ..source(1, 0.0)
    };
    // (Off on this platform: nothing, and no place refused.)
    const OFF: Effect = Effect { max: 0, ..JET };
    let off = EffectSource {
        effect: &OFF,
        ..source(2, 0.0)
    };
    assert_eq!(p.update(DT, 1.0, [quiet, off]), 0);
    assert!(p.system_mut(1).is_none() && p.system_mut(2).is_none());
    // Switched on, then off: those alive go on.
    for _ in 0..6 {
        assert_eq!(p.update(DT, 1.0, [source(1, 0.0)]), 0);
    }
    let n = p.len();
    p.update(DT, 1.0, [quiet]);
    assert_eq!(p.len(), n, "none born, none lost");
}

#[test]
fn a_quality_and_an_edit_reach_what_plays() {
    let mut p: EffectPlayer<1, 64> = EffectPlayer::new();
    for _ in 0..60 {
        p.update(DT, 0.25, [source(1, 0.0)]);
    }
    assert_eq!(p.len(), 4, "a quarter of 16");
    let quick = Effect {
        emitter: Emitter {
            speed: (9.0, 9.0),
            ..JET.emitter
        },
        max: 32,
    };
    let edited = EffectSource {
        effect: &quick,
        ..source(1, 0.0)
    };
    for _ in 0..40 {
        p.update(DT, 1.0, [edited]);
    }
    assert!(p.len() > 16, "{}", p.len());
    let of = p.system_mut(1).unwrap();
    assert!(of.particles().iter().all(|p| (p.vel.y - 9.0).abs() < 1e-2));
}

/// Two entities with one effect do not beat as one.
#[test]
fn each_source_has_a_stream_of_its_own() {
    const DUST: Effect = Effect {
        emitter: Emitter {
            spread: 1.0,
            ..JET.emitter
        },
        max: 16,
    };
    let dust = |id| EffectSource {
        effect: &DUST,
        ..source(id, 0.0)
    };
    let mut p: EffectPlayer<2, 16> = EffectPlayer::new();
    p.update(0.1, 1.0, [dust(0), dust(1)]);
    let of = |p: &mut EffectPlayer<2, 16>, id| p.system_mut(id).unwrap().particles()[0].vel;
    assert_ne!(of(&mut p, 0), of(&mut p, 1));
}

const VIEW: SceneCamera = SceneCamera {
    node: 3,
    fov_y: 1.0,
    near: 0.1,
    far: 20.0,
};

#[test]
fn a_camera_looks_along_its_node() {
    let c = VIEW.at(&at(5.0));
    let ahead = (c.target - c.eye).normalized();
    assert_eq!(c.eye, Vec3::new(5.0, 0.0, 0.0));
    let near = |a: Vec3, b: Vec3| (a - b).dot(a - b) < 1e-8;
    assert!(near(ahead, Vec3::new(0.0, 0.0, 1.0)), "{ahead:?}");
    assert!(near(c.up, Vec3::new(0.0, 1.0, 0.0)), "{:?}", c.up);
    assert_eq!((c.fov_y, c.near), (1.0, 0.1));
    // Turned and scaled: its up is the node's.
    let up = VIEW.at(&LAID).up;
    assert!(near(up, Vec3::new(-1.0, 0.0, 0.0)), "{up:?}");
    // Far from the origin it still looks where it did.
    let c = VIEW.at(&at(80_000.0));
    let ahead = (c.target - c.eye).normalized();
    assert!(
        (ahead.z - 1.0).abs() < 1e-4 && ahead.x.abs() < 1e-4,
        "{ahead:?}"
    );
    let flat = VIEW.at(&Mat34 { m: [[0.0; 4]; 3] });
    assert!(flat.target != flat.eye && flat.up != Vec3::ZERO);
}

#[test]
fn a_camera_reaches_as_far_as_it_says() {
    let ball = |z: f32| Vec3::new(5.0, 0.0, z);
    assert!(VIEW.reaches(&at(5.0), ball(19.0), 0.5));
    assert!(VIEW.reaches(&at(5.0), ball(20.4), 0.5), "some of it");
    assert!(!VIEW.reaches(&at(5.0), ball(21.0), 0.5));
    let endless = SceneCamera { far: 0.0, ..VIEW };
    assert!(endless.reaches(&at(5.0), ball(9e6), 0.5));
}

#[test]
fn a_table_answers_for_a_node() {
    static CAMERAS: SceneCameras = SceneCameras::List(&[
        SceneCamera { node: 1, ..VIEW },
        SceneCamera { node: 4, ..VIEW },
        SceneCamera { node: 9, ..VIEW },
    ]);
    let has: Vec<usize> = (0..12).filter(|&n| CAMERAS.of(n).is_some()).collect();
    assert_eq!(has, [1, 4, 9]);
    assert!(CAMERAS.iter().map(|c| c.node as usize).eq(has));
    assert_eq!((CAMERAS.len(), CAMERAS.get(3)), (3, None));
    assert!(SceneEffects::NONE.is_empty() && SceneEffects::NONE.of(0).is_none());
}

#[test]
fn records_read_back() {
    let e = SceneEffect {
        node: 7,
        effect: BlobId::from_path("particles/embers"),
        playing: true,
    };
    for e in [
        e,
        SceneEffect {
            playing: false,
            ..e
        },
    ] {
        assert_eq!(SceneEffect::read(&e.to_bytes()), e);
        assert!(SceneEffect::is_whole(&e.to_bytes()));
    }
    assert_eq!(SceneCamera::read(&VIEW.to_bytes()), VIEW);
    let bad = [
        SceneCamera { fov_y: 0.0, ..VIEW },
        SceneCamera { fov_y: 3.2, ..VIEW },
        SceneCamera {
            fov_y: f32::NAN,
            ..VIEW
        },
        SceneCamera { near: 0.0, ..VIEW },
        SceneCamera { near: 2.0, ..VIEW },
        SceneCamera { far: -1.0, ..VIEW },
        SceneCamera {
            far: f32::INFINITY,
            ..VIEW
        },
    ];
    assert!(SceneCamera::is_whole(&VIEW.to_bytes()));
    for c in bad {
        assert!(!SceneCamera::is_whole(&c.to_bytes()), "{c:?}");
    }
}
