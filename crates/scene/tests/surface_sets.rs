//! Surfaces with maps in material files, resolved scenes, TSCN v23 and
//! exported Rust code (issue #365, ADR 0121).

use trino_core::scene::{
    BakedScene, SceneError, TSCN_ENV_V22_BYTES, TSCN_HEADER, TSCN_SURFACE_VERSION,
};
use trino_core::surface_set::SURFACE_SET_BYTES;
use trino_core::{LayerBlend, SpriteId, Surface, SurfaceMaps};
use trino_scene::{
    DetailDef, Entity, LayerBlendDef, LayerDef, LayersDef, Library, LodDef, MapsDef, MaterialDef,
    ModelComponent, PaletteUse, ParallaxDef, ProjectionDef, Scene, ShadingDef, Target, bake,
    codegen, resolve_for,
};

const WALL: &str = r#"(
    version: 1,
    texture: Some("sprites/plaster"),
    gloss: 40,
    maps: (
        normal: "sprites/plaster_n",
        normal_scale: 1.5,
        orm: "sprites/plaster_orm",
        gloss: 0.8,
        metal: 0.5,
    ),
    layers: (
        mask: "sprites/wall_ctl",
        mask_repeats: 16.0,
        untile: true,
        vertex_weights: true,
        relief_mm: 20,
        slots: [
            (texture: "sprites/cracks", scale: 0.5),
            (texture: "sprites/sand", turn: 0.25, blend: Height(sharpness: 0.8)),
            (texture: "sprites/soot", blend: Multiply),
        ],
    ),
)"#;

fn wall() -> MaterialDef {
    MaterialDef::from_ron(WALL).expect("the wall's file")
}

fn stone() -> MaterialDef {
    MaterialDef {
        texture: Some("sprites/stone".into()),
        maps: Some(MapsDef {
            height: "sprites/stone_h".into(),
            relief_mm: 12,
            ..MapsDef::default()
        }),
        detail: Some(DetailDef {
            texture: "sprites/grain".into(),
            scale_log2: 2,
        }),
        ..MaterialDef::default()
    }
}

/// A house of two submeshes, each with its own surface, a post drawn whole,
/// and a second post that shares the first one's.
fn town() -> (Scene, Library) {
    let mut lib = Library::default();
    lib.materials.insert("materials/wall".into(), wall());
    lib.materials.insert("materials/stone".into(), stone());
    let plain = MaterialDef {
        tint: [9, 8, 7, 255],
        ..MaterialDef::default()
    };
    lib.materials.insert("materials/plain".into(), plain);
    let mut s = Scene::new("town");
    let of = |list: &[&str]| ModelComponent {
        materials: list.iter().map(|m| m.to_string()).collect(),
        ..ModelComponent::new("models/house")
    };
    let whole = |material: &str| ModelComponent {
        material: Some(material.into()),
        ..ModelComponent::new("models/post")
    };
    s.entities = vec![
        Entity::new("house").with_model(of(&[
            "materials/wall",
            "materials/plain",
            "materials/stone",
        ])),
        Entity::new("post").with_model(whole("materials/stone")),
        Entity::new("bare").with_model(whole("materials/plain")),
        Entity::new("post 2").with_model(whole("materials/stone")),
    ];
    (s, lib)
}

fn leak(blob: Vec<u8>) -> &'static [u8] {
    blob.leak()
}

fn version(blob: &[u8]) -> u16 {
    u16::from_le_bytes([blob[4], blob[5]])
}

#[test]
fn a_file_with_every_field_reads_and_writes_back() {
    let m = wall();
    let text = m.to_ron();
    assert_eq!(MaterialDef::from_ron(&text).unwrap(), m, "{text}");
    // Written bare, and only what is not the default.
    assert!(text.contains("maps: ("), "{text}");
    assert!(!text.contains("maps: Some"), "{text}");
    assert!(!text.contains("height:"), "{text}");
    let bare = MaterialDef::default().to_ron();
    assert!(!bare.contains("maps") && !bare.contains("layers"), "{bare}");
    // A name it doesn't know is an error, not a field that does nothing.
    let typo = WALL.replace("normal_scale", "normal_scal");
    assert!(MaterialDef::from_ron(&typo).is_err());

    let s = m.surface().expect("a surface");
    let id = |p: &str| SpriteId::from_path(p);
    assert_eq!(
        s.maps,
        SurfaceMaps {
            normal_scale_64: 96,
            gloss: 204,
            metal: 128,
            ..SurfaceMaps::new(id("sprites/plaster_n"), id("sprites/plaster_orm"))
        }
    );
    let l = s.layers.expect("layers");
    assert_eq!((l.mask, l.relief_mm), (id("sprites/wall_ctl"), 20));
    assert!(l.untile && l.vertex_weights);
    let slots = l
        .layers
        .map(|s| s.map(|s| (s.sprite, s.scale_256, s.turn_256, s.blend)));
    assert_eq!(
        slots[..3],
        [
            Some((id("sprites/cracks"), 128, 0, LayerBlend::Overlay)),
            Some((
                id("sprites/sand"),
                256,
                64,
                LayerBlend::Height { sharpness: 204 }
            )),
            Some((id("sprites/soot"), 256, 0, LayerBlend::Multiply)),
        ]
    );
    let names: Vec<String> = m.sprites().into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        [
            "texture",
            "maps.normal",
            "maps.orm",
            "layers.mask",
            "layers.slots[0].texture",
            "layers.slots[1].texture",
            "layers.slots[2].texture"
        ]
    );
}

#[test]
fn what_is_wrong_is_said_by_its_name() {
    let says = |m: &MaterialDef, what: &str| {
        let p = m.problems();
        assert!(p.iter().any(|p| p.contains(what)), "{what}: {p:?}");
    };
    assert_eq!(wall().problems(), Vec::<String>::new());
    assert_eq!(stone().problems(), Vec::<String>::new());
    let maps = |m: MapsDef| MaterialDef {
        maps: Some(m),
        ..MaterialDef::default()
    };
    says(&maps(MapsDef::default()), "maps without a picture");
    let of = MapsDef {
        normal: "sprites/n".into(),
        ..MapsDef::default()
    };
    let strong = MapsDef {
        normal_scale: 9.0,
        ..of.clone()
    };
    says(&maps(strong), "maps.normal_scale 9 is outside");
    let nan = MapsDef {
        gloss: f32::NAN,
        ..of.clone()
    };
    says(&maps(nan), "maps.gloss");
    let flat = MapsDef {
        relief_mm: 4,
        ..of.clone()
    };
    says(&maps(flat), "maps.relief_mm without maps.height");
    let both = MapsDef {
        relief_mm: 4,
        height: "sprites/h".into(),
        ..of.clone()
    };
    // Not the material's to say: a model's `relief_edges` may read that
    // relief (`scene check` asks the manifest).
    let both = maps(both);
    assert!(both.problems().is_empty(), "{:?}", both.problems());
    assert!(both.maps.unwrap().relief_beside_normal());
    let unlit = MaterialDef {
        shading: ShadingDef::Unlit,
        ..maps(of.clone())
    };
    says(&unlit, "maps do nothing under shading Unlit");
    let water = MaterialDef {
        water: Some(Default::default()),
        ..maps(of)
    };
    says(
        &water,
        "maps, layers and parallax do nothing on a water surface",
    );
    assert_eq!(water.surface(), None);

    let layers = |l: LayersDef| MaterialDef {
        layers: Some(l),
        ..MaterialDef::default()
    };
    says(&layers(LayersDef::default()), "layers without slots");
    let slot = |scale: f32, blend| LayerDef {
        texture: "sprites/a".into(),
        scale,
        blend,
        ..LayerDef::default()
    };
    let many = LayersDef {
        slots: vec![slot(1.0, LayerBlendDef::Overlay); 9],
        ..LayersDef::default()
    };
    says(&layers(many), "layers.slots has 9 entries");
    let wild = LayersDef {
        untile: true,
        slots: vec![
            slot(0.0, LayerBlendDef::Overlay),
            slot(1.0, LayerBlendDef::Height { sharpness: 2.0 }),
            LayerDef::default(),
        ],
        ..LayersDef::default()
    };
    let wild = layers(wild);
    says(&wild, "layers.slots[0].scale 0 is outside");
    says(&wild, "layers.slots[1].blend sharpness 2 is outside");
    says(&wild, "layers.slots[2] without a texture");
    says(&wild, "layers.untile without layers.mask");
}

#[test]
fn a_baked_scene_names_each_surface_once() {
    let (s, lib) = town();
    let house = [wall().surface(), None, stone().surface()];
    for target in [Target::Pc, Target::Web] {
        let r = resolve_for(&s, &lib, 0.0, target);
        assert_eq!(r.items[0].sets, house);
        assert_eq!((r.items[0].surface, r.items[1].surface), (None, house[2]));
        assert!(r.items[1].sets.is_empty() && r.items[2].surface.is_none());

        let (blob, warnings) = bake::to_tscn_for(&s, &lib, target);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(version(&blob), TSCN_SURFACE_VERSION);
        let scene = BakedScene::parse(leak(blob)).unwrap();
        assert_eq!(scene.validate_surfaces(), Ok(()));
        assert_eq!(scene.validate_surface_sets(), Ok(()));
        let sets = scene.surface_sets();
        // The submesh's stone holds its detail (its record has no room for
        // it); the post's stays with the node, so they are two sets.
        let detail = stone().params(Some([255; 4])).detail;
        assert!(detail.is_some());
        let inner = house[2].map(|s| Surface { detail, ..s });
        assert_eq!((sets.len(), sets.get(0)), (3, house[0]));
        let node = scene.node(0);
        assert_eq!(node.surface(sets), None, "it has one per submesh");
        let subs = node.submesh_surfaces().unwrap();
        let named: Vec<_> = (0..3).map(|i| sets.get(subs.set(i)?)).collect();
        assert_eq!(named, [house[0], None, inner]);
        for i in [1, 3] {
            let node = scene.node(i);
            assert_eq!(node.surface(sets), house[2], "node {i}");
            assert_eq!(node.params.detail, detail, "node {i}");
            assert!(node.submesh_surfaces().is_none());
        }
        assert_eq!(scene.node(2).surface(sets), None);
    }
}

#[test]
fn a_console_bakes_none_of_it() {
    let (s, lib) = town();
    let mut bare = lib.clone();
    for m in bare.materials.values_mut() {
        (m.maps, m.layers, m.parallax) = (None, None, None);
    }
    for target in [Target::N64, Target::N3ds] {
        let r = resolve_for(&s, &lib, 0.0, target);
        let none = |i: &trino_scene::DrawItem| i.surface.is_none() && i.sets.is_empty();
        assert!(r.items.iter().all(none));
        let (with, _) = bake::to_tscn_for(&s, &lib, target);
        let (without, _) = bake::to_tscn_for(&s, &bare, target);
        assert_eq!(with, without, "{target:?}");
    }
    // And a scene without maps is the same on the PC too: the lowest
    // version that holds it, with no table.
    let (blob, _) = bake::to_tscn_for(&s, &bare, Target::Pc);
    assert!(version(&blob) < TSCN_SURFACE_VERSION);
    let scene = BakedScene::parse(leak(blob)).unwrap();
    assert!(scene.surface_sets().is_empty());
    assert_eq!(scene.validate_surface_sets(), Ok(()));
}

#[test]
fn a_parallax_reads_writes_bakes_and_says_what_is_wrong() {
    let text = r#"(
        version: 1,
        texture: Some("sprites/stone"),
        maps: (height: "sprites/stone_h"),
        parallax: (depth_mm: 40, steps: 32, fade: (8.0, 14.5), write_depth: true),
    )"#;
    let m = MaterialDef::from_ron(text).expect("a parallax");
    let p = m.parallax.expect("its block");
    assert!(p.shadow && p.write_depth, "{p:?}");
    assert_eq!(MaterialDef::from_ron(&m.to_ron()).unwrap(), m);
    assert!(!MaterialDef::default().to_ron().contains("parallax"));
    assert!(MaterialDef::from_ron(&text.replace("steps", "step")).is_err());
    let core = m.surface().unwrap().parallax.expect("in the surface");
    assert_eq!(
        (core.depth_mm, core.steps, core.fade_dm),
        (40, 32, [80, 145])
    );

    let mut lib = Library::default();
    lib.materials.insert("materials/stone".into(), m.clone());
    let mut s = Scene::new("floor");
    s.entities = vec![Entity::new("slab").with_model(ModelComponent {
        material: Some("materials/stone".into()),
        ..ModelComponent::new("models/slab")
    })];
    let (blob, warnings) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(version(&blob), TSCN_SURFACE_VERSION);
    let scene = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(scene.node(0).surface(scene.surface_sets()), m.surface());

    let says = |m: &MaterialDef, what: &str| {
        let p = m.problems();
        assert!(p.iter().any(|p| p.contains(what)), "{what}: {p:?}");
    };
    assert_eq!(m.problems(), Vec::<String>::new());
    let with = |p: ParallaxDef| MaterialDef {
        parallax: Some(p),
        ..m.clone()
    };
    let d = ParallaxDef::DEFAULT;
    says(
        &with(ParallaxDef { depth_mm: 0, ..d }),
        "parallax.depth_mm 0 is outside",
    );
    says(
        &with(ParallaxDef { steps: 100, ..d }),
        "parallax.steps 100 is outside",
    );
    let back = ParallaxDef {
        fade: (10.0, 10.0),
        ..d
    };
    says(&with(back), "parallax.fade (10, 10)");
    // A decimetre apart, as written, is far enough.
    let close = ParallaxDef {
        fade: (5.0, 5.1),
        ..d
    };
    assert_eq!(with(close).problems(), Vec::<String>::new());
    let nothing = MaterialDef {
        maps: None,
        ..m.clone()
    };
    says(&nothing, "parallax without maps.height or layers");
    let unlit = MaterialDef {
        shading: ShadingDef::Unlit,
        ..m.clone()
    };
    says(&unlit, "parallax does nothing under shading Unlit");
    // The march reads three slots by the mesh's UVs (issue #367).
    let layered = |slots: Vec<LayerDef>| MaterialDef {
        layers: Some(LayersDef {
            slots,
            ..LayersDef::default()
        }),
        ..with(d)
    };
    let slot = || LayerDef {
        texture: "sprites/moss".into(),
        ..LayerDef::default()
    };
    let flat = LayerDef {
        projection: ProjectionDef::World { tile_m: 2.0 },
        ..slot()
    };
    let refused = "parallax with a fourth or a projected layer slot";
    says(&layered(vec![slot(), slot(), slot(), slot()]), refused);
    says(&layered(vec![flat]), refused);
    assert_eq!(layered(vec![slot(); 3]).problems(), Vec::<String>::new());
    // A palette marches its own heights.
    let palette = MaterialDef {
        maps: None,
        palette: Some(PaletteUse {
            set: "surfaces/town".into(),
        }),
        ..with(d)
    };
    assert_eq!(palette.problems(), Vec::<String>::new());
}

#[test]
fn a_cutoff_and_levels_of_detail_keep_the_surface() {
    let (mut s, mut lib) = town();
    // (A cutoff is a whole model's: the house has none.)
    s.entities.remove(0);
    lib.materials
        .get_mut("materials/stone")
        .unwrap()
        .alpha_cutoff = Some(0.5);
    let level = LodDef {
        distance: 12.0,
        path: Some("models/post_far".into()),
        ..LodDef::default()
    };
    s.entities[0]
        .model
        .as_mut()
        .unwrap()
        .lod
        .levels_mut()
        .push(level);
    let (blob, warnings) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let scene = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(scene.validate_surfaces(), Ok(()));
    let sets = scene.surface_sets();
    assert_eq!(sets.len(), 1, "the two posts share it");
    for i in [0, 2] {
        let node = scene.node(i);
        assert_eq!(node.alpha_cutoff_byte(), Some(128));
        assert_eq!(node.surface(sets), stone().surface());
        assert!(node.submesh_surfaces().is_none());
    }
    assert_eq!(scene.node(1).alpha_cutoff_byte(), None);
}

/// Maps and levels of `lod: Auto` in one scene (v27, issue #376): each is
/// read as it is alone.
#[test]
fn maps_and_automatic_levels_live_in_one_blob() {
    let (mut s, mut lib) = town();
    let alone = bake::to_tscn_for(&s, &lib, Target::Pc).0;
    let post = s.entities[1].model.as_mut().unwrap();
    post.lod = trino_scene::art::LodChain::Auto(Default::default());
    let level = trino_scene::ModelLod {
        path: "models/post.lod1".into(),
        error: 0.01,
        tris: 10,
    };
    lib.model_lods.insert("models/post".into(), vec![level]);
    lib.model_bounds
        .insert("models/post".into(), ([-1.0; 3], [1.0; 3]));
    // (With bounds known, a list of materials is held to the submeshes.)
    lib.model_submeshes.insert("models/house".into(), 3);
    let (blob, warnings) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(version(&alone), TSCN_SURFACE_VERSION);
    assert_eq!(version(&blob), trino_core::scene::TSCN_LODS_VERSION);
    let (a, b) = (leak(alone), leak(blob));
    let (a, b) = (BakedScene::parse(a).unwrap(), BakedScene::parse(b).unwrap());
    assert_eq!(b.validate_surface_sets(), Ok(()));
    assert_eq!(a.surface_sets().len(), 3);
    assert_eq!(a.surface_sets().len(), b.surface_sets().len());
    for i in 0..4 {
        let (x, y) = (a.node(i), b.node(i));
        assert_eq!(x.surface(a.surface_sets()), y.surface(b.surface_sets()));
        assert!((y.lod.reach(0) > 0.0) == (i == 1), "node {i}");
    }
    assert_eq!(b.node(1).surface(b.surface_sets()), stone().surface());
}

/// The chunk directory (v22), the sets (v23) and the levels (v27) in one
/// blob: each pointer is its own.
#[test]
fn a_chunk_lives_beside_the_sets() {
    let (s, lib) = town();
    let resolved = trino_scene::resolve_for(&s, &lib, 0.0, Target::Pc);
    let mut chunks = bake::Chunks::default();
    chunks.insert(*b"PNTM", vec![7, 8, 9]);
    let (blob, warnings) = bake::to_tscn_of(&s, &resolved, &chunks);
    assert!(warnings.is_empty(), "{warnings:?}");
    // The painted masks' chunk is their own version.
    assert_eq!(version(&blob), trino_core::scene::TSCN_PAINT_VERSION);
    let scene = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(scene.chunk(*b"PNTM"), Some(&[7, 8, 9][..]));
    assert_eq!(scene.validate_surface_sets(), Ok(()));
    assert_eq!(scene.surface_sets().len(), 3);
    let plain = BakedScene::parse(leak(bake::to_tscn_for(&s, &lib, Target::Pc).0)).unwrap();
    assert_eq!(plain.chunk(*b"PNTM"), None);
    for i in 0..4 {
        let (x, y) = (plain.node(i), scene.node(i));
        assert_eq!(
            x.surface(plain.surface_sets()),
            y.surface(scene.surface_sets())
        );
    }
}

#[test]
fn a_damaged_table_is_refused_and_draws_nothing_odd() {
    let (s, lib) = town();
    let (blob, _) = bake::to_tscn_for(&s, &lib, Target::Pc);
    let pointer = TSCN_HEADER + TSCN_ENV_V22_BYTES;
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let set = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    // The scene directory's pointer (v22) is there and empty.
    assert_eq!(blob[pointer - 8..pointer], [0; 8]);
    let length = word(&blob, pointer + 4);
    assert_eq!(length as usize, 4 + 3 * SURFACE_SET_BYTES);
    let strings = (0..blob.len() - 4)
        .rev()
        .find(|at| {
            word(&blob, *at) == 3 && blob[at + 4..].starts_with(&wall().surface().unwrap().pack())
        })
        .expect("the table in the blob");

    let refused = |b: Vec<u8>, what: &str| {
        let scene = BakedScene::parse(leak(b)).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let got = scene.validate_surface_sets();
        assert_eq!(got, Err(SceneError::BadSurfaceSets), "{what}");
        // Read anyway, no name leads out of it.
        let sets = scene.surface_sets();
        for node in scene.nodes() {
            let _ = node.surface(sets);
            let _ = node
                .submesh_surfaces()
                .map(|s| s.set(0).and_then(|i| sets.get(i)));
        }
        sets.len()
    };
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = blob.clone();
        f(&mut b);
        b
    };
    let longer = with(&|b| set(b, pointer + 4, length + 1));
    refused(longer, "a length of its own");
    assert_eq!(
        refused(with(&|b| set(b, pointer, u32::MAX)), "off the end"),
        0
    );
    assert_eq!(refused(with(&|b| set(b, strings, 2)), "a count too low"), 2);
    assert_eq!(
        refused(with(&|b| set(b, strings, 4)), "a count too high"),
        3
    );
    refused(with(&|b| set(b, strings, u32::MAX)), "a count that wraps");
}

/// The fuzz target's seed is this writer's blob (`TRINO_WRITE_SEED=1`
/// writes it again).
#[test]
fn the_fuzz_seed_is_this_writers() {
    let (s, lib) = town();
    let (blob, _) = bake::to_tscn_for(&s, &lib, Target::Pc);
    let seeds = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/tscn");
    let file = std::path::Path::new(seeds).join("surface_sets_v23");
    if std::env::var_os("TRINO_WRITE_SEED").is_some() {
        std::fs::write(&file, &blob).unwrap();
    }
    let committed = std::fs::read(&file).expect("the seed");
    assert!(committed == blob, "{} is stale", file.display());
}

/// The fuzz target's TSCN v24 (palette and projected/fourth-slot sets), v25
/// (painted instance masks, `PNTM`) and v26 (scattered plants, `FOLI`) seeds
/// are this writer's blobs (`TRINO_WRITE_SEED=1` writes them again).
#[test]
fn the_v24_v25_and_v26_fuzz_seeds_are_this_writers() {
    use trino_core::scene::{
        TSCN_FOLIAGE_VERSION, TSCN_PAINT_VERSION, TSCN_PALETTE_VERSION, mask_of,
    };
    let floor = MaterialDef::from_ron(
        r#"(
        version: 1,
        texture: Some("sprites/stone"),
        layers: (
            mask: "sprites/floor_ctl",
            mask_repeats: 4.0,
            vertex_weights: true,
            waterline: true,
            slots: [
                (texture: "sprites/moss", blend: Multiply, projection: World(tile_m: 2.0)),
                (texture: "sprites/rock", blend: Multiply, projection: Triplanar(tile_m: 3.0)),
                (texture: ""),
                (texture: "sprites/sand", blend: Multiply),
            ],
        ),
    )"#,
    )
    .expect("the floor's file");
    let pal = MaterialDef::from_ron(
        r#"(version: 1, palette: (set: "surfaces/old_town"), parallax: (depth_mm: 25))"#,
    )
    .expect("the palette material");
    let mut lib = Library::default();
    lib.surface_palettes.insert(
        "surfaces/old_town".into(),
        trino_scene::PaletteDef::from_ron(
            r#"(version: 1, entries: [(index: 0, name: "stone", color: "sprites/stone")])"#,
        )
        .expect("the palette"),
    );
    lib.materials.insert("materials/floor".into(), floor);
    lib.materials.insert("materials/pal".into(), pal);
    let mut s = Scene::new("epic_rungs");
    s.entities = vec![
        Entity::new("wall").with_model(ModelComponent {
            material: Some("materials/pal".into()),
            ..ModelComponent::new("models/wall")
        }),
        Entity::new("floor").with_model(ModelComponent {
            material: Some("materials/floor".into()),
            ..ModelComponent::new("models/floor")
        }),
    ];

    let seeds = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn"
    ));
    let check_seed = |name: &str, want_ver: u16, blob: Vec<u8>| -> &'static [u8] {
        assert_eq!(version(&blob), want_ver, "{name}");
        let file = seeds.join(name);
        if std::env::var_os("TRINO_WRITE_SEED").is_some() {
            std::fs::write(&file, &blob).unwrap();
        }
        let committed = std::fs::read(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert!(committed == blob, "{} is stale", file.display());
        leak(blob)
    };

    // v24: palette + projected/fourth-slot/waterline surface sets.
    let (v24, warnings) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let v24 = BakedScene::parse(check_seed("palette_v24", TSCN_PALETTE_VERSION, v24)).unwrap();
    assert_eq!(v24.validate_surface_sets(), Ok(()));
    assert_eq!(v24.surface_sets().len(), 2);

    // v25: painted instance masks (`PNTM` chunk of ascending (node, mask_id) records).
    let resolved = resolve_for(&s, &lib, 0.0, Target::Pc);
    let (m0, m1) = (
        trino_core::asset_id("paint/wall_0"),
        trino_core::asset_id("paint/floor_1"),
    );
    let mut pntm = Vec::new();
    for (node, id) in [(0u32, m0), (1u32, m1)] {
        pntm.extend_from_slice(&node.to_le_bytes());
        pntm.extend_from_slice(&id.to_le_bytes());
    }
    let mut chunks = bake::Chunks::default();
    chunks.insert(*b"PNTM", pntm);
    let (v25, warnings) = bake::to_tscn_of(&s, &resolved, &chunks);
    assert!(warnings.is_empty(), "{warnings:?}");
    let v25 = BakedScene::parse(check_seed("paint_v25", TSCN_PAINT_VERSION, v25)).unwrap();
    assert_eq!(mask_of(v25.masks(), 0), Some(m0));
    assert_eq!(mask_of(v25.masks(), 1), Some(m1));

    // v26: scattered foliage patch blobs (`FOLI` chunk).
    let (p0, p1) = (
        trino_core::asset_id("foliage/patch_0"),
        trino_core::asset_id("foliage/patch_1"),
    );
    chunks.insert(
        trino_core::foliage::FOLI_TAG,
        trino_scene::foliage::foli_chunk(&[p0, p1]),
    );
    let (v26, warnings) = bake::to_tscn_of(&s, &resolved, &chunks);
    assert!(warnings.is_empty(), "{warnings:?}");
    let v26 = BakedScene::parse(check_seed("foliage_v26", TSCN_FOLIAGE_VERSION, v26)).unwrap();
    let foli: Vec<u32> = v26
        .chunk(trino_core::foliage::FOLI_TAG)
        .and_then(trino_core::foliage::foli_ids)
        .unwrap()
        .collect();
    assert_eq!(foli, [p0, p1]);
}

#[test]
fn exported_code_holds_the_same_sets() {
    let (s, lib) = town();
    let (code, warnings) = codegen::to_rust_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let bytes = 3 * SURFACE_SET_BYTES;
    let head = format!("pub static SURFACE_SETS: [u8; {bytes}] = [");
    let (_, rest) = code.split_once(&head).expect("the table");
    let (table, rest) = rest.split_once("];").unwrap();
    let table: Vec<u8> = table
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    assert!(rest.contains("pub const fn surface_sets()"), "{rest}");
    let (blob, _) = bake::to_tscn_for(&s, &lib, Target::Pc);
    let baked = BakedScene::parse(leak(blob)).unwrap().surface_sets();
    let sets = trino_core::SurfaceSets::new(&table);
    assert!(sets.iter().eq(baked.iter()) && sets.len() == 3);
    assert!(code.contains("node_surfaces_with_sets(&["), "{code}");
    assert!(code.contains("&[1, 0, 2]"), "{code}");
    assert!(code.contains("node_surface(3, None)"), "{code}");

    // A console's says it has none; a game names it all the same.
    let (code, _) = codegen::to_rust_for(&s, &lib, Target::N64);
    assert!(code.contains("trino_core::SurfaceSets::NONE"), "{code}");
    assert!(!code.contains("SURFACE_SETS:") && !code.contains("node_surface("));
    // And where no platform has any there is nothing at all.
    let mut bare = lib.clone();
    for m in bare.materials.values_mut() {
        (m.maps, m.layers, m.parallax) = (None, None, None);
    }
    let (code, _) = codegen::to_rust_for(&s, &bare, Target::Pc);
    assert!(!code.contains("surface_sets"), "{code}");
}

/// Issue #188: a file's fourth slot, projections and waterline are the set
/// built in code, and come back from a baked scene as they were written.
#[test]
fn a_files_ground_layers_are_the_set_built_in_code() {
    use trino_core::{SurfaceLayer, SurfaceLayers};
    const FLOOR: &str = r#"(
        version: 1,
        texture: Some("sprites/stone"),
        layers: (
            mask: "sprites/floor_ctl",
            mask_repeats: 4.0,
            vertex_weights: true,
            waterline: true,
            slots: [
                (texture: "sprites/moss", blend: Multiply, projection: World(tile_m: 2.0)),
                (texture: "sprites/rock", blend: Multiply, projection: Triplanar(tile_m: 3.0)),
                (texture: ""),
                (texture: "sprites/sand", blend: Multiply),
            ],
        ),
    )"#;
    let def = MaterialDef::from_ron(FLOOR).expect("the floor's file");
    let layer = |texture: &str, scale| {
        SurfaceLayer::new(SpriteId::from_path(texture), scale, LayerBlend::Multiply)
    };
    let scale = def.layers.as_ref().expect("layers").slots[0].scale;
    let mut want = SurfaceLayers::new(SpriteId::from_path("sprites/floor_ctl"), 4.0)
        .with(0, layer("sprites/moss", scale).world(2.0))
        .with(1, layer("sprites/rock", scale).triplanar(3.0))
        .with(3, layer("sprites/sand", scale))
        .wetting();
    want.vertex_weights = true;
    assert_eq!(def.layers.as_ref().expect("layers").core(), want);

    let mut lib = Library::default();
    lib.materials.insert("materials/floor".into(), def.clone());
    let mut s = Scene::new("floor");
    s.entities = vec![Entity::new("floor").with_model(ModelComponent {
        material: Some("materials/floor".into()),
        ..ModelComponent::new("models/floor")
    })];
    let (blob, warnings) = bake::to_tscn_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let scene = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(scene.validate_surface_sets(), Ok(()));
    let read = scene.node(0).surface(scene.surface_sets());
    assert_eq!(read, def.surface());
    assert_eq!(read.and_then(|s| s.layers), Some(want));
}

/// A tile too large to keep exactly is said, with what is drawn instead
/// (issue #188).
#[test]
fn a_tile_kept_coarser_than_written_is_said() {
    let said = |tile_m: f32| {
        let text = format!(
            r#"(version: 1, texture: Some("sprites/stone"), layers: (slots: [
                (texture: "sprites/moss", projection: World(tile_m: {tile_m:?})),
            ]))"#
        );
        let def = MaterialDef::from_ron(&text).expect("the file");
        def.layers.expect("layers").problems().join("\n")
    };
    assert_eq!(said(2.0), "");
    assert_eq!(said(3.0), "");
    assert!(said(100.0).contains("is drawn as 85.33"), "{}", said(100.0));
    assert!(
        said(200.0).contains("is drawn as 256.00"),
        "{}",
        said(200.0)
    );
}
