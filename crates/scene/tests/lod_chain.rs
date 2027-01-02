//! A model's LOD chain in the scene format — full mesh → light mesh →
//! impostor → nothing — with distances per platform: the RON, what
//! `resolve_for` keeps on each platform, the impostor descriptor each one
//! gets from the library, and the TSCN and codegen exports.

use trino_core::{BakedScene, Impostor, LodPick, SpriteId, Vec3};
use trino_scene::art::{AutoLod, LodChain};
use trino_scene::{
    Entity, LodAt, LodDef, LodDraw, LodPlatforms, ModelComponent, ModelLod, Scene, Target, bake,
    codegen, resolve_for,
};

fn imp(tile: u16) -> Impostor {
    Impostor {
        sprite: SpriteId::from_path("sprites/impostor-tree"),
        views: 8,
        cols: 4,
        tile,
        size: 6.0,
        center: Vec3::new(0.0, 3.0, 0.0),
    }
}

fn library() -> trino_scene::Library {
    let mut lib = trino_scene::Library::default();
    // The N64's atlas has smaller tiles.
    lib.impostors.insert(
        "impostors/tree".into(),
        [Some(imp(64)), Some(imp(16)), Some(imp(64)), Some(imp(64))],
    );
    lib
}

fn scene() -> Scene {
    let mut s = Scene::new("forest");
    s.entities.push(
        Entity::new("tree").with_model(ModelComponent {
            lod: vec![
                LodDef {
                    distance: 60.0,
                    ..LodDef::default()
                },
                LodDef {
                    distance: 12.0,
                    path: Some("models/tree-light".into()),
                    ..LodDef::default()
                },
                LodDef {
                    distance: 30.0,
                    impostor: Some("impostors/tree".into()),
                    platforms: LodPlatforms {
                        n64: Some(LodAt::Never),
                        n3ds: Some(LodAt::At(20.0)),
                        ..LodPlatforms::default()
                    },
                    ..LodDef::default()
                },
            ]
            .into(),
            ..ModelComponent::new("models/tree")
        }),
    );
    s
}

fn leak(b: Vec<u8>) -> &'static [u8] {
    Box::leak(b.into_boxed_slice())
}

#[test]
fn the_chain_round_trips_through_ron() {
    let s = scene();
    let text = s.to_ron();
    assert!(
        text.contains("impostor: Some(\"impostors/tree\")"),
        "{text}"
    );
    assert!(text.contains("n64: Some(Never)") && text.contains("n3ds: Some(At(20.0))"));
    assert_eq!(Scene::from_ron(&text).unwrap(), s);
    // A level written by hand with the short forms.
    let hand = r#"(version: 3, name: "x", entities: [(name: "t", model: Some((
        path: "models/t",
        lod: [(distance: 9.0, impostor: Some("impostors/t"), platforms: (pc: Some(At(15.0))))],
    )))])"#;
    let parsed = Scene::from_ron(hand).unwrap();
    let l = &parsed.entities[0].model.as_ref().unwrap().lod[0];
    assert_eq!(l.distance_on(Target::Pc), Some(15.0));
    assert_eq!(l.distance_on(Target::N64), Some(9.0));
}

#[test]
fn each_platform_gets_its_own_chain() {
    let (s, lib) = (scene(), library());
    let chain = |t: Target| -> Vec<(f32, LodDraw)> {
        let r = resolve_for(&s, &lib, 0.0, t);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        r.items[0]
            .lod
            .iter()
            .map(|l| (l.distance, l.draw.clone()))
            .collect()
    };
    let light = LodDraw::Model(
        trino_core::ModelId::from_path("models/tree-light"),
        "models/tree-light".into(),
    );
    assert_eq!(
        chain(Target::Pc),
        vec![
            (12.0, light.clone()),
            (30.0, LodDraw::Impostor("impostors/tree".into(), imp(64))),
            (60.0, LodDraw::Cull),
        ]
    );
    // No impostor on the N64: the light mesh draws until the cull.
    assert_eq!(
        chain(Target::N64),
        vec![(12.0, light.clone()), (60.0, LodDraw::Cull)]
    );
    // The 3DS switches to it earlier, sorted before nothing changes.
    assert_eq!(
        chain(Target::N3ds),
        vec![
            (12.0, light),
            (20.0, LodDraw::Impostor("impostors/tree".into(), imp(64))),
            (60.0, LodDraw::Cull),
        ]
    );
    // The editor's preview distance and the game's eye agree.
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    let item = &r.items[0];
    assert_eq!(item.lod_at(40.0), LodPick::Impostor(imp(64)));
    assert_eq!(item.lod_from(Vec3::new(0.0, 0.0, 40.0)), item.lod_at(40.0));
    assert_eq!(item.level_at(5.0), None);
    assert_eq!(item.level_at(31.0), Some(1));
}

#[test]
fn exports_carry_the_impostor_and_a_missing_one_warns() {
    let (s, lib) = (scene(), library());
    for (t, tile) in [
        (Target::Pc, Some(64)),
        (Target::N64, None),
        (Target::N3ds, Some(64)),
    ] {
        let (blob, warnings) = bake::to_tscn_for(&s, &lib, t);
        assert!(warnings.is_empty());
        let node = BakedScene::parse(leak(blob)).unwrap().node(0);
        match (node.lod_from(Vec3::new(0.0, 0.0, 35.0)), tile) {
            (LodPick::Impostor(i), Some(tile)) => assert_eq!(i.tile, tile),
            (LodPick::Model(_), None) => {}
            (other, _) => panic!("{t:?}: {other:?}"),
        }
    }
    let (code, _) = codegen::to_rust_for(&s, &lib, Target::Pc);
    assert!(
        code.contains("impostor: Some(Impostor { sprite: SpriteId(") && code.contains("tile: 64"),
        "{code}"
    );
    assert!(code.contains("/* impostors/tree */"));
    let (n64, _) = codegen::to_rust_for(&s, &lib, Target::N64);
    assert!(!n64.contains("Some(Impostor"), "skipped on the N64");

    // Not baked: a warning names the fix, and that level draws nothing.
    let r = resolve_for(&s, &trino_scene::Library::default(), 0.0, Target::Pc);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("impostors/tree") && w.contains("impostor bake")),
        "{:?}",
        r.warnings
    );
    assert_eq!(r.items[0].lod[1].draw, LodDraw::Cull);
}

/// A LOD level's start on a hardware tier (issue #54): `n64_expanded: At(d)`
/// pushes it out on the Expansion Pak; a tier without its own start takes
/// its console's; the text round-trips.
#[test]
fn a_tier_starts_a_level_at_its_own_distance_or_its_consoles() {
    let at = LodPlatforms {
        n64: Some(LodAt::At(12.0)),
        n64_expanded: Some(LodAt::At(20.0)),
        n3ds: Some(LodAt::Never),
        ..LodPlatforms::default()
    };
    assert_eq!(at.get(Target::N64Expanded), Some(&LodAt::At(20.0)));
    assert_eq!(at.get(Target::N64), Some(&LodAt::At(12.0)));
    assert_eq!(at.get(Target::N3dsNew), Some(&LodAt::Never), "the 3DS's");
    assert_eq!(at.own(Target::N3dsNew), None);
    assert_eq!(at.get(Target::Pc), None);
    let text = ron::to_string(&at).unwrap();
    assert!(text.contains("n64_expanded:Some(At(20.0))"), "{text}");
    assert_eq!(ron::from_str::<LodPlatforms>(&text).unwrap(), at);
}

/// What the bake made of the tree: two levels, in a model of two metres.
fn library_with_levels() -> trino_scene::Library {
    let mut lib = library();
    let bounds = ([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]);
    for model in ["models/tree", "models/bare"] {
        lib.model_bounds.insert(model.into(), bounds);
    }
    let level = |k: usize, error: f32, tris: usize| ModelLod {
        path: format!("models/tree.lod{k}"),
        error,
        tris,
    };
    let levels = vec![level(1, 0.01, 300), level(2, 0.04, 80)];
    lib.model_lods.insert("models/tree".into(), levels);
    lib
}

/// `lod: Auto` (issue #376, ADR 0132): each platform's levels are the ones the
/// bake made of the model it draws, twice as far on an object twice as large,
/// and the baked scene and the exported code pick what the editor draws.
#[test]
fn auto_is_worked_out_where_the_entity_stands() {
    let text = r#"(version: 18, name: "x", entities: [
        (name: "small", model: Some((path: "models/tree", lod: Auto))),
        (name: "large", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 2.0, 2.0)), model: Some((
            path: "models/tree",
            lod: Auto(pixels: 2.0, cull: Some(200.0), impostor: Some("impostors/tree")),
        ))),
    ])"#;
    let (s, lib) = (Scene::from_ron(text).unwrap(), library_with_levels());
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let (small, large) = (&r.items[0].lod, &r.items[1].lod);
    let drawn = |l: &trino_scene::LodItem| match &l.draw {
        LodDraw::Model(_, path) => path.clone(),
        LodDraw::Impostor(name, _) => name.clone(),
        LodDraw::Cull => "nothing".into(),
    };
    let of = |lod: &[_]| lod.iter().map(drawn).collect::<Vec<_>>();
    assert_eq!(of(small), ["models/tree.lod1", "models/tree.lod2"]);
    let all = [
        "models/tree.lod1",
        "models/tree.lod2",
        "impostors/tree",
        "nothing",
    ];
    assert_eq!(of(large), all);
    // One centimetre is a pixel of 1080 lines at 9.35 m, and the object
    // reaches the corner of its box.
    let start = small[0].start((1.0, 1.0));
    assert!((start - 9.353 - 6.0f32.sqrt()).abs() < 1e-2, "{start}");
    // Twice the size and two pixels allowed: the same metres, twice the reach.
    let big = large[0].start((1.0, 1.0));
    assert!((big - 9.353 - 2.0 * 6.0f32.sqrt()).abs() < 1e-2, "{big}");

    let (blob, warnings) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let baked = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(baked.version(), trino_core::scene::TSCN_LODS_VERSION);
    let mut picks = std::collections::BTreeSet::new();
    for (i, item) in r.items.iter().enumerate() {
        for d in 0..260 {
            let eye = Vec3::new(0.0, 0.0, d as f32);
            let node = baked.node(i).lod_from(eye);
            assert_eq!(node, item.lod_from(eye), "node {i} at {d} m");
            picks.insert(format!("{node:?}"));
        }
    }
    assert_eq!(
        picks.len(),
        5,
        "the mesh, two levels, the impostor, nothing"
    );
    let (code, _) = codegen::to_rust_for(&s, &lib, Target::Pc);
    assert!(
        code.contains("lod: Lods::Auto(&[(LodLevel { distance: "),
        "{code}"
    );
}

/// A variant's model brings its own levels; one without any is said, and is
/// drawn whole. A list written by hand keeps the scene's version.
#[test]
fn auto_follows_the_platforms_model_and_says_what_is_missing() {
    let mut s = scene();
    let (lib, auto) = (library_with_levels(), LodChain::Auto(AutoLod::default()));
    let (by_hand, _) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(u16::from_le_bytes([by_hand[4], by_hand[5]]) < trino_core::scene::TSCN_LODS_VERSION);
    s.entities[0].model.as_mut().unwrap().lod = auto;
    s.entities[0].platforms.n64 = Some(trino_scene::Variant {
        model: Some("models/bare".into()),
        ..Default::default()
    });
    let pc = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!((pc.items[0].lod.len(), pc.warnings.len()), (2, 0));
    let n64 = resolve_for(&s, &lib, 0.0, Target::N64);
    assert!(n64.items[0].lod.is_empty());
    let said = &n64.warnings;
    assert!(
        said.len() == 1 && said[0].starts_with("tree: ") && said[0].contains("`models/bare`"),
        "{said:?}"
    );
}

/// The fuzz target's TSCN v27 seed is this writer's blob (`TRINO_WRITE_SEED=1`
/// writes it again).
#[test]
fn the_fuzz_seed_of_automatic_levels_is_this_writers() {
    let text = r#"(version: 18, name: "x", entities: [
        (name: "small", model: Some((path: "models/tree", lod: Auto))),
        (name: "large", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 2.0, 2.0)), model: Some((
            path: "models/tree",
            lod: Auto(pixels: 2.0, cull: Some(200.0), impostor: Some("impostors/tree")),
        ))),
    ])"#;
    let s = Scene::from_ron(text).unwrap();
    let (blob, _) = bake::to_tscn_for(&s, &library_with_levels(), Target::Pc);
    assert_eq!(
        u16::from_le_bytes([blob[4], blob[5]]),
        trino_core::scene::TSCN_LODS_VERSION
    );
    let file =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/tscn/lods_v27");
    if std::env::var_os("TRINO_WRITE_SEED").is_some() {
        std::fs::write(&file, &blob).unwrap();
    }
    let committed = std::fs::read(&file).expect("the seed");
    assert!(committed == blob, "{} is stale", file.display());
}
