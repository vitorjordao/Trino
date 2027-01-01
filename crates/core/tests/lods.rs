//! Levels of detail as a scene draws them (issue #376, ADR 0132): chains of
//! `lod: Auto` that move with the picture, the level kept until the camera is
//! a tenth nearer, and the two levels a change dissolves between.

use trino_core::math::Vec2;
use trino_core::render3d::Light;
use trino_core::scene::{
    self, LOD_FADE_SECONDS, LOD_RECORD_BYTES, LOD_RETURN, LodLevel, LodPick, LodState, LodStates,
    Lods, NodeOpts, lod_view,
};
use trino_core::{
    Camera3, Caps, Color, Entity, EntityStore, FrameStats, LodFade, LodTag, Mat34, Material,
    ModelId, ModelParams, NO_CELL, Renderer, SceneNode, SpriteId, SpriteParams, SubmeshSurface,
    Tags, Transform3, Vec3,
};

const FULL: ModelId = ModelId(1);
const NEAR: ModelId = ModelId(2);
const FAR: ModelId = ModelId(3);

/// Two levels worked out from their errors, and a cull written by hand.
const AUTO: &[(LodLevel, f32)] = &[
    (LodLevel::model(10.0, Some(NEAR)), 2.0),
    (LodLevel::model(40.0, Some(FAR)), 2.0),
    (LodLevel::model(60.0, None), 0.0),
];

fn node(lod: Lods) -> SceneNode {
    SceneNode {
        name: "wall",
        tags: Tags::List(&[]),
        matrix: Mat34::IDENTITY,
        model: Some(FULL),
        params: ModelParams::DEFAULT,
        anim: None,
        collider: None,
        lod,
        sound: None,
        cell: NO_CELL,
        vis: None,
        glow: None,
        character: None,
        access: None,
        surfaces: None,
        light: 0,
        mask: None,
    }
}

/// What was asked to be drawn, and under which fade.
struct Log {
    caps: Caps,
    view: f32,
    fades: bool,
    fade: Option<LodFade>,
    drawn: Vec<(ModelId, Option<LodFade>, bool)>,
    /// What the `lod` view is told of the next draw, and was of each.
    tag: LodTag,
    tags: Vec<LodTag>,
}

impl Log {
    fn new(fades: bool) -> Log {
        Log {
            caps: Caps::PC,
            view: 1.0,
            fades,
            fade: None,
            drawn: Vec::new(),
            tag: LodTag::BASE,
            tags: Vec::new(),
        }
    }
}

impl Renderer for Log {
    fn caps(&self) -> &Caps {
        &self.caps
    }
    fn lod_view(&self) -> f32 {
        self.view
    }
    fn set_lod_fade(&mut self, fade: Option<LodFade>) -> bool {
        self.fade = fade;
        self.fades
    }
    fn set_draw_lod(&mut self, lod: LodTag) {
        self.tag = lod;
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
    fn set_camera(&mut self, _: &Camera3) {}
    fn set_light(&mut self, _: &Light) {}
    fn draw_model(&mut self, m: ModelId, t: &Transform3, mat: Material, p: &ModelParams) {
        self.draw_model_matrix(m, &t.matrix(), mat, p);
    }
    fn draw_model_matrix(&mut self, m: ModelId, _: &Mat34, _: Material, _: &ModelParams) {
        self.drawn.push((m, self.fade, false));
        self.tags.push(self.tag);
    }
    fn draw_model_submeshes(
        &mut self,
        m: ModelId,
        _: &Mat34,
        _: Material,
        _: &ModelParams,
        _: &[SubmeshSurface],
    ) {
        self.drawn.push((m, self.fade, true));
        self.tags.push(self.tag);
    }
    fn end_frame(&mut self) {}
    fn stats(&self) -> FrameStats {
        FrameStats::default()
    }
}

/// A frame of `nodes` seen from `z`, with what each drew last.
fn frame(r: &mut Log, n: &[SceneNode], z: f32, s: &mut [LodState], dt: f32) -> Vec<(ModelId, u8)> {
    r.drawn.clear();
    let mut opts = NodeOpts {
        lod: LodStates { levels: s, dt },
        ..NodeOpts::none()
    };
    let eye = Vec3::new(0.0, 0.0, z);
    scene::draw_nodes_opts(r, n, &Mat34::IDENTITY, 0.0, eye, u64::MAX, &mut opts);
    assert!(r.fade.is_none(), "a fade is over with its draw");
    let amount = |f: Option<LodFade>| match f {
        None => 255,
        Some(f) if f.out => 255 - f.amount,
        Some(f) => f.amount,
    };
    r.drawn.iter().map(|(m, f, _)| (*m, amount(*f))).collect()
}

#[test]
fn a_level_worked_out_moves_with_the_picture_and_one_by_hand_does_not() {
    let lods = Lods::Auto(AUTO);
    let at = |d: f32, view: f32| lods.pick_from(Some(FULL), d * d, 1.0, view, None).0;
    // The nominal picture: 10 and 40 past the two metres it reaches.
    assert_eq!(at(11.9, 1.0), LodPick::Model(FULL));
    assert_eq!(at(12.1, 1.0), LodPick::Model(NEAR));
    assert_eq!(at(42.1, 1.0), LodPick::Model(FAR));
    assert_eq!(at(60.0, 1.0), LodPick::None);
    // Half the lines: half the distance, and the reach is still two metres.
    assert_eq!(at(6.9, 0.5), LodPick::Model(FULL));
    assert_eq!(at(7.1, 0.5), LodPick::Model(NEAR));
    assert_eq!(at(22.1, 0.5), LodPick::Model(FAR));
    // Twice: the far level would start at 82, past the cull, which holds.
    assert_eq!(at(21.9, 2.0), LodPick::Model(FULL));
    assert_eq!(at(59.9, 2.0), LodPick::Model(NEAR));
    assert_eq!(at(60.0, 2.0), LodPick::None);
    // The bias moves them all, as it always did.
    let biased = lods.pick_from(Some(FULL), 100.0 * 100.0, 2.0, 1.0, None).0;
    assert_eq!(biased, LodPick::Model(FAR));
    let hand = [
        LodLevel::model(10.0, Some(NEAR)),
        LodLevel::model(40.0, None),
    ];
    let hand = Lods::List(Vec::from(hand).leak());
    for d in 1..60 {
        let d = d as f32;
        let (pick, _) = hand.pick_from(Some(FULL), d * d, 1.5, 0.2, None);
        assert_eq!(pick, hand.pick_biased(Some(FULL), d * d, 1.5));
    }
}

#[test]
fn the_picture_beside_the_nominal_one() {
    let sixty = 60f32.to_radians();
    assert!((lod_view(1080.0, sixty) - 1.0).abs() < 2e-3);
    assert!((lod_view(2160.0, sixty) - 2.0).abs() < 4e-3);
    assert!((lod_view(240.0, sixty) - 240.0 / 1080.0).abs() < 1e-3);
    // A narrow lens brings things near.
    let want = 30f32.to_radians().tan() / 10f32.to_radians().tan();
    // (To a hundredth: the core's sine is its own polynomial.)
    assert!((lod_view(1080.0, 20f32.to_radians()) - want).abs() < 1e-2 * want);
    // No lens divides by nothing.
    assert!(lod_view(1080.0, 0.0).is_finite());
}

#[test]
fn baked_records_say_the_same_as_the_list() {
    let mut bytes = Vec::new();
    for (l, reach) in AUTO {
        let d = if *reach > 0.0 {
            -l.distance
        } else {
            l.distance
        };
        bytes.extend_from_slice(&d.to_le_bytes());
        bytes.extend_from_slice(&l.model.map_or(0, |m| m.0).to_le_bytes());
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&reach.to_le_bytes());
        bytes.resize(bytes.len().next_multiple_of(LOD_RECORD_BYTES), 0);
    }
    let (list, packed) = (Lods::Auto(AUTO), Lods::Packed(bytes.leak()));
    assert!(list.iter().eq(packed.iter()));
    assert!((0..4).all(|i| list.reach(i) == packed.reach(i)));
    for d in 0..140 {
        let d = d as f32 * 0.5;
        for last in [None, Some(0), Some(1), Some(2), Some(3)] {
            let pick = |l: &Lods| l.pick_from(Some(FULL), d * d, 1.0, 0.7, last);
            assert_eq!(pick(&list), pick(&packed), "{d} {last:?}");
        }
    }
}

/// The criterion of issue #376: a camera that breathes by 1 % on a border
/// changes level at most once, and without the states it changes every time.
#[test]
fn a_camera_breathing_one_percent_switches_once() {
    let mut r = Log::new(false);
    let nodes = [node(Lods::Auto(AUTO)), node(Lods::Auto(AUTO))];
    for border in [12.0f32, 42.0, 60.0] {
        let mut states = [LodState::NEW; 2];
        let (mut changes, mut bare) = (0, 0);
        let (mut last, mut last_bare) = (None, None);
        for i in 0..240 {
            let z = border * if i % 2 == 0 { 0.99 } else { 1.01 };
            let now = frame(&mut r, &nodes, z, &mut states, 1.0 / 60.0);
            changes += usize::from(last.replace(now.clone()).is_some_and(|l| l != now));
            let now = nodes[0].lod.pick(Some(FULL), z * z);
            bare += usize::from(last_bare.replace(now).is_some_and(|l| l != now));
        }
        assert_eq!((changes, bare), (1, 239), "at {border}");
        // A tenth nearer it does come back.
        let z = border * LOD_RETURN - 0.01;
        let back = frame(&mut r, &nodes, z, &mut states, 1.0 / 60.0);
        assert_ne!(Some(back), last, "at {border}");
    }
}

#[test]
fn a_change_dissolves_and_ends() {
    let mut r = Log::new(true);
    let nodes = [node(Lods::Auto(AUTO))];
    let mut states = [LodState::NEW];
    let dt = 1.0 / 60.0;
    // The first picture of a node is never a fade.
    assert_eq!(frame(&mut r, &nodes, 11.0, &mut states, dt), [(FULL, 255)]);
    let mut last = 0;
    let mut frames = 0;
    loop {
        let drawn = frame(&mut r, &nodes, 13.0, &mut states, dt);
        if drawn.len() == 1 {
            assert_eq!(drawn, [(NEAR, 255)]);
            break;
        }
        // Together they are one picture, and no frame jumps.
        let [(FULL, old), (NEAR, new)] = drawn[..] else {
            panic!("{drawn:?}")
        };
        assert_eq!(u32::from(old) + u32::from(new), 255);
        assert!(new >= last && new - last <= 18, "{last} to {new}");
        last = new;
        frames += 1;
    }
    let seconds = frames as f32 * dt;
    assert!((seconds - LOD_FADE_SECONDS).abs() <= 2.0 * dt, "{seconds}");
    // Turned back half way, it goes on from where it is.
    for _ in 0..8 {
        frame(&mut r, &nodes, 45.0, &mut states, dt);
    }
    let there = frame(&mut r, &nodes, 45.0, &mut states, dt);
    let back = frame(&mut r, &nodes, 30.0, &mut states, dt);
    assert_eq!(there[1].0, FAR);
    assert_eq!((back[0], back[1].0), (there[1], NEAR));
    // A cull fades too, and a paused game holds the picture.
    for _ in 0..40 {
        frame(&mut r, &nodes, 30.0, &mut states, dt);
    }
    frame(&mut r, &nodes, 70.0, &mut states, dt);
    let gone = frame(&mut r, &nodes, 70.0, &mut states, 0.1);
    assert_eq!(gone.len(), 1, "what goes alone: {gone:?}");
    assert!((140..=160).contains(&gone[0].1), "{gone:?}");
    assert_eq!(frame(&mut r, &nodes, 70.0, &mut states, 0.0), gone);
    assert!(frame(&mut r, &nodes, 70.0, &mut states, 1.0).is_empty());
}

#[test]
fn a_target_that_cannot_fade_switches_at_once() {
    let mut r = Log::new(false);
    let nodes = [node(Lods::Auto(AUTO))];
    let mut states = [LodState::NEW];
    assert_eq!(frame(&mut r, &nodes, 11.0, &mut states, 0.1), [(FULL, 255)]);
    assert_eq!(frame(&mut r, &nodes, 13.0, &mut states, 0.1), [(NEAR, 255)]);
    assert_eq!(frame(&mut r, &nodes, 11.0, &mut states, 0.1), [(NEAR, 255)]);
    assert_eq!(frame(&mut r, &nodes, 10.7, &mut states, 0.1), [(FULL, 255)]);
}

/// Without states the calls a game always made draw what they always drew.
#[test]
fn without_states_nothing_is_kept_and_nothing_fades() {
    let mut r = Log::new(true);
    let nodes = [node(Lods::Auto(AUTO))];
    for z in [13.0, 11.0, 13.0, 11.9] {
        r.drawn.clear();
        scene::draw_nodes(
            &mut r,
            &nodes,
            &Mat34::IDENTITY,
            0.0,
            Vec3::new(0.0, 0.0, z),
        );
        let want = if z > 12.0 { NEAR } else { FULL };
        assert_eq!(r.drawn, [(want, None, false)]);
    }
}

/// A level made from the model has its submeshes: the node's own materials go
/// on it. Another model written by hand does not.
#[test]
fn a_level_made_from_the_model_keeps_its_materials() {
    let surfaces: &'static _ = Box::leak(Box::new(trino_core::node_surfaces(&[
        SubmeshSurface::of(&ModelParams::DEFAULT),
        SubmeshSurface::of(&ModelParams::DEFAULT),
    ])));
    const HAND: &[LodLevel] = &[LodLevel::model(10.0, Some(NEAR))];
    let hand = Lods::List(HAND);
    let mut r = Log::new(false);
    for (lods, own) in [(Lods::Auto(AUTO), true), (hand, false)] {
        let n = [SceneNode {
            surfaces: Some(surfaces),
            ..node(lods)
        }];
        frame(&mut r, &n, 20.0, &mut [LodState::NEW], 0.1);
        assert_eq!(r.drawn, [(NEAR, None, own)]);
        frame(&mut r, &n, 5.0, &mut [LodState::NEW], 0.1);
        assert_eq!(r.drawn, [(FULL, None, true)]);
    }
}

#[test]
fn entities_keep_their_level_by_slot() {
    let mut r = Log::new(true);
    let mut store: EntityStore<4> = EntityStore::new();
    let id = store
        .spawn(Entity::from_node(&node(Lods::Auto(AUTO))))
        .unwrap();
    let mut states = [LodState::NEW; 4];
    let mut draw = |store: &EntityStore<4>, z: f32, dt: f32| {
        r.drawn.clear();
        let lod = LodStates {
            levels: &mut states,
            dt,
        };
        let eye = Vec3::new(0.0, 0.0, z);
        store.draw_in_opts(&mut r, &Mat34::IDENTITY, 0.0, eye, u64::MAX, lod);
        r.drawn.iter().map(|d| d.0).collect::<Vec<_>>()
    };
    assert_eq!(draw(&store, 11.0, 0.1), [FULL]);
    assert_eq!(draw(&store, 13.0, 0.1), [FULL, NEAR]);
    assert_eq!(draw(&store, 13.0, 1.0), [NEAR]);
    assert_eq!(draw(&store, 11.5, 0.1), [NEAR], "a tenth nearer, not less");
    // Another entity in the slot starts on its own.
    store.despawn(id);
    assert!(draw(&store, 11.5, 0.1).is_empty());
    let id = store.spawn(Entity::from_node(&node(Lods::Auto(AUTO))));
    assert_eq!(draw(&store, 11.5, 0.1), [FULL]);
    // With no picture between the two, too.
    draw(&store, 13.0, 1.0);
    assert_eq!(draw(&store, 11.5, 1.0), [NEAR]);
    store.despawn(id.unwrap());
    store.spawn(Entity::from_node(&node(Lods::Auto(AUTO))));
    assert_eq!(draw(&store, 11.5, 0.1), [FULL]);
}

/// A camera that passes two starts within one fade: the picture never jumps,
/// and ends at the level it asked for.
#[test]
fn a_fast_crossing_of_two_starts_has_no_jump() {
    let mut r = Log::new(true);
    let nodes = [node(Lods::Auto(AUTO))];
    for turns in [&[13.0, 45.0][..], &[45.0, 13.0, 5.0], &[13.0, 45.0, 5.0]] {
        let mut states = [LodState::NEW];
        let dt = 1.0 / 60.0;
        let mut before = frame(&mut r, &nodes, 11.0, &mut states, dt);
        let share = |f: &[(ModelId, u8)], m: ModelId| {
            let of = f.iter().filter(|d| d.0 == m).map(|d| i32::from(d.1));
            of.sum::<i32>()
        };
        for (i, z) in turns.iter().enumerate() {
            let last = i + 1 == turns.len();
            for _ in 0..if last { 60 } else { 5 } {
                let now = frame(&mut r, &nodes, *z, &mut states, dt);
                for m in [FULL, NEAR, FAR] {
                    let jump = (share(&now, m) - share(&before, m)).abs();
                    assert!(jump <= 18, "{turns:?} at {z}: {before:?} to {now:?}");
                }
                before = now;
            }
        }
        let want = Lods::Auto(AUTO).pick(Some(FULL), turns.last().unwrap().powi(2));
        assert_eq!(before, [(want.model().unwrap(), 255)]);
    }
}

/// At every amount the two draws share the pixels out: none twice, none left.
#[test]
fn the_two_levels_share_the_pixels_out() {
    for amount in 0..=255u8 {
        let fade = |out| LodFade { amount, out };
        let mut new = 0;
        for (x, y) in (0..16).map(|i| (i % 4, i / 4)) {
            assert_ne!(fade(true).has(x, y), fade(false).has(x, y));
            assert_eq!(fade(false).has(x, y), fade(false).has(x + 4, y + 8));
            new += u32::from(fade(false).has(x, y));
        }
        // As many of the sixteen as the amount says.
        assert_eq!(new, (u32::from(amount) + 7) / 16, "{amount}");
    }
}

/// Each of the two draws of a change says its own level to the `lod` view
/// (ADR 0119), by its place in the chain: a mesh that comes twice is the one
/// that was picked.
#[test]
fn every_draw_says_its_own_level() {
    const TWICE: &[(LodLevel, f32)] = &[
        (LodLevel::model(10.0, Some(NEAR)), 2.0),
        (LodLevel::model(20.0, Some(FAR)), 2.0),
        (LodLevel::model(40.0, Some(NEAR)), 2.0),
    ];
    let levels = |l: &[u8]| l.iter().map(|&l| LodTag::level(l)).collect::<Vec<_>>();
    let steps: [(f32, f32, &[u8]); 7] = [
        (5.0, 0.1, &[0]),
        (13.0, 0.1, &[0, 1]),
        (13.0, 1.0, &[1]),
        (25.0, 0.1, &[1, 2]),
        (25.0, 1.0, &[2]),
        (45.0, 0.1, &[2, 3]),
        (45.0, 1.0, &[3]),
    ];
    let mut r = Log::new(true);
    let nodes = [node(Lods::Auto(TWICE))];
    let mut store: EntityStore<1> = EntityStore::new();
    store.spawn(Entity::from_node(&nodes[0])).unwrap();
    let (mut of_node, mut of_slot) = ([LodState::NEW], [LodState::NEW]);
    for (z, dt, want) in steps {
        r.tags.clear();
        frame(&mut r, &nodes, z, &mut of_node, dt);
        assert_eq!(r.tags, levels(want), "a node at {z}");
        r.tags.clear();
        let lod = LodStates {
            levels: &mut of_slot,
            dt,
        };
        let eye = Vec3::new(0.0, 0.0, z);
        store.draw_in_opts(&mut r, &Mat34::IDENTITY, 0.0, eye, u64::MAX, lod);
        assert_eq!(r.tags, levels(want), "an entity at {z}");
        assert_eq!(r.tag, LodTag::BASE, "a level is over with its draw");
    }
}
