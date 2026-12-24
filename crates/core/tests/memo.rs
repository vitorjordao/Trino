//! `trino_core::memo`: a backend's per-draw command memo. A key covers the
//! model, the generation (camera/light/meshes), the tint, the shading and
//! every matrix bit; anything else about the surface keeps a draw out of
//! the memo. Hits return exactly what was stored; a changed draw or a new
//! generation misses.

use trino_core::math3d::Mat34;
use trino_core::memo::{self, MemoKey, MemoSlot};
use trino_core::{
    AnimRef, ClipId, Color, DetailTexture, ModelParams, Shading, SpriteId, TexFilter, Vec3,
};

fn at(x: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(x, 0.0, 2.0))
}

#[test]
fn a_repeated_draw_hits_and_anything_it_depends_on_misses() {
    let mut slots = vec![MemoSlot::<4>::EMPTY; 64];
    let plain = ModelParams::DEFAULT;
    let k = MemoKey::new(7, 0, &at(1.0), &plain).unwrap();
    assert!(memo::find(&slots, &k).is_none(), "empty");
    memo::store(&mut slots, k, [1, 2, 3, 4], 12);
    let hit = memo::find(&slots, &k).expect("same draw");
    assert_eq!((hit.words, hit.extra), ([1, 2, 3, 4], 12));
    // Updated in place, it stays under its key.
    memo::find_mut(&mut slots, &k).unwrap().words[3] = 9;
    assert_eq!(memo::find(&slots, &k).unwrap().words, [1, 2, 3, 9]);
    // Every input of the key matters.
    let other = [
        MemoKey::new(8, 0, &at(1.0), &plain),
        MemoKey::new(7, 1, &at(1.0), &plain),
        MemoKey::new(7, 0, &at(1.0 + f32::EPSILON), &plain),
        MemoKey::new(7, 0, &at(1.0), &ModelParams::tinted(Color::rgb(255, 0, 0))),
        MemoKey::new(
            7,
            0,
            &at(1.0),
            &ModelParams {
                shading: Shading::Unlit,
                ..plain
            },
        ),
        // A double-sided draw's command culls nothing.
        MemoKey::new(
            7,
            0,
            &at(1.0),
            &ModelParams {
                double_sided: true,
                ..plain
            },
        ),
    ];
    for o in other {
        let o = o.unwrap();
        assert_ne!(o, k);
        assert!(memo::find(&slots, &o).is_none_or(|s| s.words != [1, 2, 3, 4]));
    }
}

#[test]
fn only_plain_draws_are_memoized() {
    let m = at(0.0);
    for p in [
        ModelParams {
            emissive: Color::rgb(0, 0, 1),
            ..ModelParams::DEFAULT
        },
        ModelParams {
            anim: Some(AnimRef {
                clip: ClipId(0),
                time: 0.0,
                blend: None,
                over: trino_core::AnimBlend::NONE,
                ik: trino_core::anim::IkPose::NONE,
                pose: 0,
            }),
            ..ModelParams::DEFAULT
        },
        ModelParams {
            palette: Some([Color::WHITE; 4]),
            ..ModelParams::DEFAULT
        },
    ] {
        assert!(MemoKey::new(1, 0, &m, &p).is_none(), "{p:?}");
    }
    assert!(MemoKey::new(1, 0, &m, &ModelParams::tinted(Color::rgba(9, 9, 9, 9))).is_some());
}

#[test]
fn textured_draws_are_keyed_by_texture_filter_and_detail() {
    let m = at(0.0);
    let tex = |t: u32| ModelParams {
        texture: Some(SpriteId(t)),
        ..ModelParams::DEFAULT
    };
    let keys = [
        MemoKey::new(1, 0, &m, &ModelParams::DEFAULT),
        MemoKey::new(1, 0, &m, &tex(3)),
        MemoKey::new(1, 0, &m, &tex(4)),
        MemoKey::new(
            1,
            0,
            &m,
            &ModelParams {
                filter: TexFilter::Point,
                ..tex(3)
            },
        ),
        MemoKey::new(
            1,
            0,
            &m,
            &ModelParams {
                detail: Some(DetailTexture {
                    sprite: SpriteId(9),
                    scale_log2: 2,
                }),
                ..tex(3)
            },
        ),
        MemoKey::new(
            1,
            0,
            &m,
            &ModelParams {
                detail: Some(DetailTexture {
                    sprite: SpriteId(9),
                    scale_log2: 3,
                }),
                ..tex(3)
            },
        ),
    ];
    for (i, a) in keys.iter().enumerate() {
        assert!(a.is_some());
        for b in &keys[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn a_clamped_texture_is_remembered_and_a_scroll_or_a_decal_is_not() {
    use trino_core::{DrawFlags, UvScroll};
    let key = |flags, uv_scroll| {
        let p = ModelParams {
            texture: Some(SpriteId(3)),
            flags,
            uv_scroll,
            ..ModelParams::DEFAULT
        };
        MemoKey::new(1, 0, &at(0.0), &p)
    };
    let (none, clamp) = (DrawFlags::NONE, DrawFlags::CLAMP);
    let still = UvScroll::NONE;
    assert!(key(clamp, still).is_some());
    assert_eq!(key(clamp, still), key(clamp, still));
    // The two commands address the texture differently.
    assert_ne!(key(clamp, still), key(none, still));
    for flags in [none, clamp] {
        assert_eq!(key(flags, UvScroll::new(0.5, 0.0)), None);
        assert_eq!(key(flags.with(DrawFlags::DECAL), still), None);
    }
}

#[test]
fn a_full_memo_replaces_and_an_empty_one_never_hits() {
    let mut none: Vec<MemoSlot<2>> = Vec::new();
    let k = MemoKey::new(1, 0, &at(0.0), &ModelParams::DEFAULT).unwrap();
    memo::store(&mut none, k, [1, 1], 0);
    assert!(memo::find(&none, &k).is_none());
    // 300 draws into 64 slots: each lookup returns its own command or
    // nothing, never another draw's.
    let mut slots = vec![MemoSlot::<2>::EMPTY; 64];
    let keys: Vec<MemoKey> = (0..300)
        .map(|i| MemoKey::new(i, 3, &at(i as f32), &ModelParams::DEFAULT).unwrap())
        .collect();
    for (i, k) in keys.iter().enumerate() {
        memo::store(&mut slots, *k, [i as u32, 0], i as u32);
    }
    let mut hits = 0;
    for (i, k) in keys.iter().enumerate() {
        if let Some(s) = memo::find(&slots, k) {
            assert_eq!(s.words[0], i as u32);
            hits += 1;
        }
    }
    assert!(hits > 0 && hits <= 64, "{hits}");
    // The empty slot never matches a real key (generation 0).
    let fresh = vec![MemoSlot::<2>::EMPTY; 8];
    let zero = MemoKey::new(0, 0, &Mat34 { m: [[0.0; 4]; 3] }, &ModelParams::DEFAULT).unwrap();
    assert!(memo::find(&fresh, &zero).is_none());
}

#[test]
fn evicts_says_whether_a_store_replaces_another_draw() {
    // One set: WAYS slots.
    let mut slots = vec![MemoSlot::<4>::EMPTY; memo::WAYS];
    let plain = ModelParams::DEFAULT;
    let keys: Vec<MemoKey> = (0..=memo::WAYS as u32)
        .map(|m| MemoKey::new(7 + m, 0, &at(1.0), &plain).unwrap())
        .collect();
    let a = keys[0];
    assert!(!memo::evicts(&slots, &a), "an empty slot evicts nothing");
    memo::store(&mut slots, a, [1; 4], 0);
    assert!(
        !memo::evicts(&slots, &a),
        "the same draw again replaces itself"
    );
    for k in &keys[1..memo::WAYS] {
        assert!(!memo::evicts(&slots, k), "a free way takes it");
        memo::store(&mut slots, *k, [2; 4], 0);
    }
    assert!(
        memo::evicts(&slots, &keys[memo::WAYS]),
        "a full set: another draw evicts one"
    );
    assert!(!memo::evicts(&Vec::<MemoSlot<4>>::new(), &a), "no memo");
}

/// GitHub #139: draws that share a set keep their entries (a direct-mapped
/// memo made two such draws rebuild each other every frame), and a full
/// set replaces the way used least recently.
#[test]
fn a_set_keeps_its_draws_and_replaces_the_least_recently_used() {
    let mut slots = vec![MemoSlot::<1>::EMPTY; memo::WAYS];
    let plain = ModelParams::DEFAULT;
    let keys: Vec<MemoKey> = (0..=memo::WAYS as u32)
        .map(|m| MemoKey::new(100 + m, 0, &at(2.0), &plain).unwrap())
        .collect();
    // Frame 1: every way of the set, alternating draws all hit after.
    for (i, k) in keys[..memo::WAYS].iter().enumerate() {
        memo::store_at(&mut slots, *k, [i as u32], 0, 1);
    }
    for (i, k) in keys[..memo::WAYS].iter().enumerate() {
        assert_eq!(memo::find(&slots, k).unwrap().words, [i as u32]);
    }
    // Frame 2 uses all but the second: a new draw takes the second's way.
    for (i, k) in keys[..memo::WAYS].iter().enumerate() {
        if i != 1 {
            memo::touch(memo::find_mut(&mut slots, k).unwrap(), 2);
        }
    }
    memo::store_at(&mut slots, keys[memo::WAYS], [99], 0, 2);
    assert!(
        memo::find(&slots, &keys[1]).is_none(),
        "the least recent went"
    );
    for k in keys
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .map(|(_, k)| k)
    {
        assert!(memo::find(&slots, k).is_some());
    }
}

/// GitHub #139: `MemoKey::placed` keeps a draw's key while it moves a
/// little (the backend re-places the command), and parts it from a draw
/// elsewhere or shaped otherwise.
#[test]
fn a_placed_key_follows_a_small_move() {
    let plain = ModelParams::DEFAULT;
    let k = MemoKey::placed(7, 0, &at(1.0), &plain).unwrap();
    assert_eq!(
        MemoKey::placed(7, 0, &at(1.001), &plain).unwrap(),
        k,
        "1 mm"
    );
    assert_ne!(MemoKey::placed(7, 0, &at(1.5), &plain).unwrap(), k);
    assert_ne!(MemoKey::placed(8, 0, &at(1.0), &plain).unwrap(), k);
    assert_ne!(
        MemoKey::placed(7, 0, &at(1.0), &ModelParams::tinted(Color::rgb(9, 9, 9))).unwrap(),
        k
    );
    let turned = Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::ONE,
        Vec3::new(1.0, 0.0, 2.0),
    );
    assert_ne!(MemoKey::placed(7, 0, &turned, &plain).unwrap(), k);
    // The exact key still tells them apart.
    assert_ne!(
        MemoKey::new(7, 0, &at(1.001), &plain),
        MemoKey::new(7, 0, &at(1.0), &plain)
    );
}
