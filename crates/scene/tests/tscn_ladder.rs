//! The TSCN version ladder (ADR 0053 and ADR 0035 §20): the writer picks the
//! lowest version that holds the scene, so a feature a scene does not use
//! costs it nothing and its bytes do not change.
//!
//! | the scene has | written as |
//! |---|---|
//! | no turned box, no props | v9, byte for byte as before turned boxes existed |
//! | turned boxes, no props | v10, exactly what the physics 2.2 writer wrote |
//! | props, with or without turned boxes | v11: v10's layout plus the props pointer |
//! | a surface per submesh on some node | v12: v11's layout plus the surfaces pointer |
//! | an emissive strength or a metal on some draw | v13: v12's layout |
//! | a decal, a clamped or a scrolling texture on some draw | v14: v12's layout |
//! | a stylized liquid on some node, with or without the rest | v15: v12's layout |
//! | a light on some node, with or without the rest | v16: v12's layout plus the lights pointer |
//! | several blocks of props on a node or one that is off, with or without the rest | v17: v16's layout |
//! | an enumeration, flags, a structure, a block reference or a curve in some props | v18: v16's layout |
//! | a particle effect or a camera on some node, with or without the rest | v19: v16's layout plus two pointers |
//! | a stylized toon surface (ramp/outline) on some node | v21: v19's layout |
//! | a surface with maps on some node (`surface_sets.rs`) | v23: v19's layout plus two pointers |
//! | a level of `lod: Auto` on some node, with or without the rest | v27: v23's layout |
//!
//! Rung 1 is pinned by `no_props_golden.rs` (bytes from `main`). Rung 2 is
//! pinned here against bytes written by the physics 2.2 writer
//! (`TRINO_WRITE_GOLDEN=<dir>` writes them again, only to be run on a
//! checkout whose writer is the one to compare against).

use trino_core::BakedScene;
use trino_core::physics::BakedPhysics;
use trino_core::scene::SceneError;
use trino_core::scene::{
    TSCN_BASE_VERSION, TSCN_BLOCKS_VERSION, TSCN_CASCADES_VERSION, TSCN_CUTOFF_VERSION,
    TSCN_ENV_BYTES, TSCN_HEADER, TSCN_LIGHTS_VERSION, TSCN_LIQUID_VERSION, TSCN_LODS_VERSION,
    TSCN_MATERIAL_VERSION, TSCN_PROPS_VERSION, TSCN_SURFACE_VERSION, TSCN_SURFACES_VERSION,
    TSCN_TABLES_VERSION, TSCN_TEXTURE_VERSION, TSCN_TOON_VERSION, TSCN_TYPES_VERSION, TSCN_VERSION,
    TSCN_WIND_VERSION, TscnView,
};
use trino_scene::{
    ColliderComponent, Entity, Library, ModelComponent, PropValue, PropsComponent, Scene, ShapeDef,
    bake,
};

const TURNED: &str = "turned_boxes.tscn";

fn boxed(name: &str, at: [f32; 3], turn: f32) -> Entity {
    let mut e = Entity::new(name)
        .at(at)
        .with_model(ModelComponent::new("models/wall"));
    e.transform.rot = [0.0, turn, 0.0];
    e.collider = Some(ColliderComponent {
        shape: ShapeDef::Box {
            size: [4.0, 2.0, 1.0],
        },
        ..Default::default()
    });
    e
}

/// Two boxes, one of them turned 30 degrees about Y, and one a quarter turn
/// (a quarter turn is an aligned box with its halves swapped, not a turn).
fn turned() -> Scene {
    let mut s = Scene::new("turned");
    s.entities.push(boxed("floor", [0.0, -0.5, 0.0], 0.0));
    s.entities.push(boxed("wall", [5.0, 1.0, 2.0], 30.0));
    s.entities.push(boxed("side", [-5.0, 1.0, 2.0], 90.0));
    s
}

fn straight() -> Scene {
    let mut s = Scene::new("straight");
    s.entities.push(boxed("floor", [0.0, -0.5, 0.0], 0.0));
    s.entities.push(boxed("side", [-5.0, 1.0, 2.0], 90.0));
    s
}

fn with_props(mut s: Scene) -> Scene {
    s.entities[0].props = Some(PropsComponent::new("k").with("n", PropValue::I32(7)));
    s
}

/// A scene whose first node has a second block of props.
fn with_blocks(s: Scene) -> Scene {
    let mut s = with_props(s);
    let first = s.entities[0].props.clone().unwrap();
    s.entities[0].set_blocks(vec![first, PropsComponent::new("k")]);
    s
}

/// A scene whose first node has a structure in its props.
fn with_types(s: Scene) -> Scene {
    let mut s = with_props(s);
    let inner = trino_scene::PropField::new("x", PropValue::I32(1));
    let first = s.entities[0].props.take().unwrap();
    s.entities[0].props = Some(first.with("s", PropValue::Struct(vec![inner])));
    s
}

fn with_light(mut s: Scene) -> Scene {
    s.entities[1].light = Some(trino_scene::LightComponent::default());
    s
}

/// A scene whose first node carries a particle effect.
fn with_fire(mut s: Scene) -> Scene {
    s.entities[0].particles = Some(trino_scene::ParticlesComponent::new("particles/fire"));
    s
}

/// A scene whose last node is a camera.
fn with_eye(mut s: Scene) -> Scene {
    let last = s.entities.last_mut().unwrap();
    last.camera = Some(trino_scene::CameraComponent::default());
    s
}

/// A scene whose first node draws a model under two materials.
fn with_materials(mut s: Scene) -> Scene {
    s.entities[0].model.as_mut().unwrap().materials = vec!["".into(), "".into()];
    s
}

fn version(blob: &[u8]) -> u16 {
    u16::from_le_bytes([blob[4], blob[5]])
}

fn bake(s: &Scene) -> Vec<u8> {
    let (blob, warnings) = bake::to_tscn(s, &Library::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

/// `s` with its last node's model under a metal.
fn metal(mut s: Scene) -> Scene {
    let last = s.entities.last_mut().unwrap();
    last.model.as_mut().unwrap().material = Some("materials/steel".into());
    s
}

fn bake_metal(s: &Scene) -> Vec<u8> {
    bake_steel(s, false)
}

/// The metal clamps its texture too.
fn bake_poster(s: &Scene) -> Vec<u8> {
    bake_steel(s, true)
}

fn bake_steel(s: &Scene, clamp: bool) -> Vec<u8> {
    let mut lib = Library::default();
    let steel = trino_scene::MaterialDef {
        metal: 0x5A,
        wrap: if clamp {
            trino_scene::WrapDef::Clamp
        } else {
            trino_scene::WrapDef::Repeat
        },
        ..Default::default()
    };
    lib.materials.insert("materials/steel".into(), steel);
    let (blob, warnings) = bake::to_tscn(s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

/// `s` with its last node's model a stylized toon surface (v21, ADR 0115).
fn bake_toon(s: &Scene) -> Vec<u8> {
    let mut lib = Library::default();
    let cel = trino_scene::MaterialDef {
        ramp: Some(Default::default()),
        outline: Some(Default::default()),
        ..Default::default()
    };
    lib.materials.insert("materials/steel".into(), cel);
    let (blob, warnings) = bake::to_tscn(&metal(s.clone()), &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

/// `s` with its last node's model a liquid.
fn bake_liquid(s: &Scene) -> Vec<u8> {
    let mut lib = Library::default();
    let pool = trino_scene::MaterialDef {
        liquid: Some(Box::default()),
        ..Default::default()
    };
    lib.materials.insert("materials/steel".into(), pool);
    let (blob, warnings) = bake::to_tscn(&metal(s.clone()), &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

/// A liquid, and beside it a poster that clamps its texture: v14's.
fn bake_liquid_and_poster(s: &Scene) -> Vec<u8> {
    let mut lib = Library::default();
    let pool = trino_scene::MaterialDef {
        liquid: Some(Box::default()),
        ..Default::default()
    };
    let poster = trino_scene::MaterialDef {
        wrap: trino_scene::WrapDef::Clamp,
        ..Default::default()
    };
    lib.materials.insert("materials/steel".into(), pool);
    lib.materials.insert("materials/poster".into(), poster);
    let mut s = metal(s.clone());
    s.entities[0].model.as_mut().unwrap().material = Some("materials/poster".into());
    let (blob, warnings) = bake::to_tscn(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

/// `s` with its last node's model carrying an alpha cutoff (v20).
fn bake_cutoff(s: &Scene) -> Vec<u8> {
    let mut lib = Library::default();
    let card = trino_scene::MaterialDef {
        alpha_cutoff: Some(0.5),
        ..Default::default()
    };
    lib.materials.insert("materials/steel".into(), card);
    let (blob, warnings) = bake::to_tscn(&metal(s.clone()), &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

/// The scene with sun cascades (v28, ADR 0135).
fn cascaded(mut s: Scene) -> Vec<u8> {
    s.environment.shadows = Some(trino_scene::ShadowsDef {
        cascades: 3,
        ..Default::default()
    });
    bake(&s)
}

/// The scene with a wind (v29, ADR 0130), which may hold cascades too.
fn windy(mut s: Scene) -> Vec<u8> {
    s.environment.wind = Some(Default::default());
    bake(&s)
}

/// `s` with its last node's levels worked out from what the bake made (v27).
fn bake_auto(mut s: Scene) -> Vec<u8> {
    let mut lib = Library::default();
    let model = s.entities.last_mut().unwrap().model.as_mut().unwrap();
    model.lod = trino_scene::art::LodChain::Auto(Default::default());
    let path = model.path.clone();
    let level = trino_scene::ModelLod {
        path: format!("{path}.lod1"),
        error: 0.01,
        tris: 10,
    };
    lib.model_lods.insert(path.clone(), vec![level]);
    lib.model_bounds.insert(path, ([-1.0; 3], [1.0; 3]));
    let (blob, warnings) = bake::to_tscn(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

fn physics_bytes(blob: &[u8]) -> Vec<u8> {
    let view = TscnView::parse(blob).unwrap();
    let section = view.physics().expect("the scene has colliders");
    // The section is the bytes the environment points at.
    let at = TSCN_HEADER + TSCN_ENV_BYTES - 8;
    let off = u32::from_le_bytes(blob[at..at + 4].try_into().unwrap()) as usize;
    let len = u32::from_le_bytes(blob[at + 4..at + 8].try_into().unwrap()) as usize;
    let strings = blob.len() - data_table_len(blob);
    let _ = section;
    blob[strings + off..strings + off + len].to_vec()
}

/// Where the data table starts is where the nodes end: header, the
/// environment `version` says, the nodes.
fn data_table_len(blob: &[u8]) -> usize {
    let env = TSCN_ENV_BYTES
        + match version(blob) {
            TSCN_PROPS_VERSION => 8,
            TSCN_SURFACES_VERSION..=TSCN_LIQUID_VERSION => 16,
            TSCN_LIGHTS_VERSION..=TSCN_TYPES_VERSION => 24,
            TSCN_TABLES_VERSION..=TSCN_CUTOFF_VERSION => 40,
            _ => 0,
        };
    let nodes = u32::from_le_bytes(blob[8..12].try_into().unwrap()) as usize;
    blob.len() - (TSCN_HEADER + env + nodes * trino_core::scene::TSCN_NODE_BYTES)
}

fn yawed(blob: &[u8]) -> usize {
    let bytes = physics_bytes(blob);
    BakedPhysics::parse(&bytes).unwrap().yawed()
}

#[test]
fn a_scene_with_no_turned_box_and_no_props_is_v9() {
    let blob = bake(&straight());
    assert_eq!(version(&blob), TSCN_BASE_VERSION);
    assert_eq!(yawed(&blob), 0);
    assert_eq!(
        blob.len() - data_table_len(&blob),
        TSCN_HEADER + TSCN_ENV_BYTES + 2 * trino_core::scene::TSCN_NODE_BYTES
    );
    // A scene with no collider at all is v9 too (no physics section).
    let mut bare = Scene::new("bare");
    bare.entities.push(Entity::new("a"));
    assert_eq!(version(&bake(&bare)), TSCN_BASE_VERSION);
}

#[test]
fn a_scene_with_a_turned_box_is_the_v10_blob_the_physics_writer_wrote() {
    let blob = bake(&turned());
    assert_eq!(version(&blob), TSCN_VERSION);
    assert_eq!(
        yawed(&blob),
        1,
        "the 30 degree box; the quarter turn is aligned"
    );
    if let Ok(dir) = std::env::var("TRINO_WRITE_GOLDEN") {
        std::fs::write(std::path::PathBuf::from(dir).join(TURNED), &blob).unwrap();
        return;
    }
    let want = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(TURNED),
    )
    .unwrap();
    assert!(
        blob == want,
        "the TSCN of a scene with turned boxes changed ({} bytes, was {})",
        blob.len(),
        want.len()
    );
    // Loads as a v10 scene whose physics sees the turn.
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    assert_eq!(baked.version(), TSCN_VERSION);
    assert!(baked.props_section().is_empty());
}

#[test]
fn props_make_it_v11_with_or_without_turned_boxes_and_the_physics_is_v10s() {
    // No turned box + props: v11, with the section a v9 scene has.
    let plain = bake(&straight());
    let blob = bake(&with_props(straight()));
    assert_eq!(version(&blob), TSCN_PROPS_VERSION);
    assert_eq!(
        yawed(&blob),
        0,
        "no turned box: the section's turn count is 0"
    );
    assert_eq!(
        physics_bytes(&blob),
        physics_bytes(&plain),
        "the physics section of a v11 file with no turned box is the v9 one, byte for byte"
    );
    // The environment is v10's plus the props pointer, the nodes are the same.
    assert_eq!(
        blob.len() - data_table_len(&blob),
        plain.len() - data_table_len(&plain) + 8
    );

    // Turned boxes + props: v11 and the v10 section.
    let blob = bake(&with_props(turned()));
    assert_eq!(version(&blob), TSCN_PROPS_VERSION);
    assert_eq!(yawed(&blob), 1);
    assert_eq!(physics_bytes(&blob), physics_bytes(&bake(&turned())));
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    assert_eq!(baked.props(0).unwrap().get_i32("n"), Some(7));
}

#[test]
fn each_version_loads_and_the_next_is_refused() {
    for (blob, v) in [
        (bake(&straight()), TSCN_BASE_VERSION),
        (bake(&turned()), TSCN_VERSION),
        (bake(&with_props(turned())), TSCN_PROPS_VERSION),
        (bake(&with_materials(turned())), TSCN_SURFACES_VERSION),
        (bake_metal(&metal(turned())), TSCN_MATERIAL_VERSION),
        (bake_poster(&metal(turned())), TSCN_TEXTURE_VERSION),
        (bake_liquid(&with_props(turned())), TSCN_LIQUID_VERSION),
        (bake_liquid_and_poster(&turned()), TSCN_LIQUID_VERSION),
        (bake(&with_light(with_props(turned()))), TSCN_LIGHTS_VERSION),
        (bake(&with_blocks(turned())), TSCN_BLOCKS_VERSION),
        (
            bake(&with_blocks(with_light(turned()))),
            TSCN_BLOCKS_VERSION,
        ),
        (bake(&with_types(turned())), TSCN_TYPES_VERSION),
        (bake(&with_types(with_light(turned()))), TSCN_TYPES_VERSION),
        (bake(&with_fire(turned())), TSCN_TABLES_VERSION),
        (bake(&with_eye(turned())), TSCN_TABLES_VERSION),
        (bake(&with_eye(with_fire(turned()))), TSCN_TABLES_VERSION),
        (bake(&with_fire(with_props(turned()))), TSCN_TABLES_VERSION),
        (
            bake(&with_fire(with_types(with_light(turned())))),
            TSCN_TABLES_VERSION,
        ),
        (bake_cutoff(&turned()), TSCN_CUTOFF_VERSION),
        (
            bake_cutoff(&with_fire(with_types(with_light(turned())))),
            TSCN_CUTOFF_VERSION,
        ),
        (bake_toon(&turned()), TSCN_TOON_VERSION),
        (bake_toon(&with_fire(turned())), TSCN_TOON_VERSION),
        (bake_auto(turned()), TSCN_LODS_VERSION),
        (
            bake_auto(with_fire(with_types(with_light(turned())))),
            TSCN_LODS_VERSION,
        ),
        (cascaded(turned()), TSCN_CASCADES_VERSION),
        (
            cascaded(with_fire(with_types(with_light(turned())))),
            TSCN_CASCADES_VERSION,
        ),
        (windy(turned()), TSCN_WIND_VERSION),
        (
            windy(with_fire(with_types(with_light(turned())))),
            TSCN_WIND_VERSION,
        ),
    ] {
        assert_eq!(version(&blob), v);
        // (The versions from the surfaces' to the levels' are other issues' of #381.)
        for next in [TSCN_SURFACE_VERSION + 1, TSCN_WIND_VERSION + 1] {
            let mut other = blob.clone();
            other[4..6].copy_from_slice(&next.to_le_bytes());
            assert_eq!(
                BakedScene::parse(Box::leak(other.into_boxed_slice())).unwrap_err(),
                SceneError::UnsupportedVersion(next)
            );
        }
        // Every section of it is whole, the ones it has not got too.
        let view = TscnView::parse(&blob).unwrap();
        view.validate_props().unwrap();
        view.validate_surfaces().unwrap();
        view.validate_lights().unwrap();
        view.validate_tables().unwrap();
        let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
        baked.validate_props().unwrap();
        baked.validate_surfaces().unwrap();
        baked.validate_lights().unwrap();
        baked.validate_tables().unwrap();
        baked.validate_surface_sets().unwrap();
    }
}

/// From v17 on the lights pointer is there without a light: no length is no
/// section, whole as long as no node names a light.
#[test]
fn a_blob_with_the_pointer_and_no_light_is_whole() {
    let blob = bake(&with_blocks(with_light(turned())));
    let at = TSCN_HEADER + trino_core::scene::TSCN_ENV_V12_BYTES;
    assert_ne!(blob[at + 4..at + 8], [0; 4], "the section's length");
    let whole = |blob: &[u8]| {
        let own = BakedScene::parse(blob.to_vec().leak()).unwrap();
        let own = own.validate_lights();
        assert_eq!(TscnView::parse(blob).unwrap().validate_lights(), own);
        own
    };
    whole(&blob).unwrap();
    let mut cut = blob.clone();
    cut[at + 4..at + 8].copy_from_slice(&[0; 4]);
    assert_eq!(whole(&cut), Err(SceneError::BadLights), "a node names one");
    // Damage is not "no section".
    let mut dark = bake(&with_blocks(turned()));
    whole(&dark).unwrap();
    dark[at..at + 8].copy_from_slice(&[0xff, 0xff, 0xff, 0x7f, 4, 0, 0, 0]);
    assert_eq!(whole(&dark), Err(SceneError::BadLights), "out of the blob");
}

#[test]
fn a_metal_makes_it_v13_and_keeps_every_section_of_the_lower_rungs() {
    // Alone: both pointers there, both sections empty.
    let blob = bake_metal(&metal(turned()));
    assert_eq!(physics_bytes(&blob), physics_bytes(&bake(&turned())));
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    baked.validate_props().unwrap();
    baked.validate_surfaces().unwrap();
    assert!(baked.props_section().is_empty() && baked.node(0).surfaces.is_none());
    assert_eq!(baked.node(2).params.metal, 0x5A);
    // With props and submesh materials.
    let blob = bake_metal(&metal(with_props(with_materials(turned()))));
    assert_eq!(version(&blob), TSCN_MATERIAL_VERSION);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    baked.validate_surfaces().unwrap();
    assert_eq!(baked.props(0).unwrap().get_i32("n"), Some(7));
    assert!(baked.node(0).surfaces.is_some());
    assert_eq!(baked.node(2).params.metal, 0x5A);
}

#[test]
fn materials_make_it_v12_and_keep_everything_else_of_the_lower_rungs() {
    // A scene with materials: v12, the v11 environment (props pointer, empty
    // here) plus the surfaces pointer; the nodes and the physics are the ones
    // the scene had without them.
    let plain = bake(&turned());
    let blob = bake(&with_materials(turned()));
    assert_eq!(version(&blob), TSCN_SURFACES_VERSION);
    assert_eq!(yawed(&blob), 1);
    assert_eq!(physics_bytes(&blob), physics_bytes(&plain));
    assert_eq!(
        blob.len() - data_table_len(&blob),
        plain.len() - data_table_len(&plain) + 16
    );
    let baked = BakedScene::parse(Box::leak(blob.clone().into_boxed_slice())).unwrap();
    assert!(
        baked.props_section().is_empty(),
        "v12 without props has none"
    );
    baked.validate_surfaces().unwrap();
    baked.validate_props().unwrap();
    assert!(baked.node(0).surfaces.is_some());
    // With props too.
    let both = bake(&with_props(with_materials(turned())));
    assert_eq!(version(&both), TSCN_SURFACES_VERSION);
    let baked = BakedScene::parse(Box::leak(both.into_boxed_slice())).unwrap();
    assert_eq!(baked.props(0).unwrap().get_i32("n"), Some(7));
    assert!(baked.node(0).surfaces.is_some());
    // The view a streamed scene is read through checks it too.
    let view = TscnView::parse(&blob).unwrap();
    view.validate_surfaces().unwrap();
}

/// A light changes nothing of what was there: the same physics and props,
/// the same nodes but for the word of the one that carries it, eight bytes of
/// environment and its section more.
#[test]
fn a_light_makes_it_v16_and_leaves_the_rest() {
    use trino_core::scene::{TSCN_ACCESS_BYTES, TSCN_NODE_BYTES, TSCN_PHYSICS_BYTES};
    for rung in [
        straight(),
        turned(),
        with_props(turned()),
        with_materials(turned()),
    ] {
        let before = bake(&rung);
        assert!(version(&before) < TSCN_LIGHTS_VERSION);
        let mut lit = rung.clone();
        lit.entities[1].light = Some(trino_scene::LightComponent::default());
        let blob = bake(&lit);
        assert_eq!(version(&blob), TSCN_LIGHTS_VERSION);
        assert_eq!(physics_bytes(&blob), physics_bytes(&before));
        let nodes = |b: &[u8]| {
            let end = b.len() - data_table_len(b);
            b[end - rung.entities.len() * TSCN_NODE_BYTES..end].to_vec()
        };
        // (But for the word of the second one that names it.)
        let mut named = nodes(&before);
        let word = 2 * TSCN_NODE_BYTES - TSCN_ACCESS_BYTES - TSCN_PHYSICS_BYTES - 2;
        assert_eq!(named[word..word + 2], [0, 0]);
        named[word] = 1;
        assert!(nodes(&blob) == named);
        let read = |b: &[u8]| BakedScene::parse(b.to_vec().leak()).unwrap();
        let (a, b) = (read(&before), read(&blob));
        assert_eq!(a.props_section().is_empty(), b.props_section().is_empty());
        b.validate_lights().unwrap();
        b.validate_surfaces().unwrap();
        for (i, (x, y)) in a.nodes().zip(b.nodes()).enumerate() {
            assert_eq!(y.light, (i == 1) as u16);
            assert_eq!((x.name, x.matrix, x.model), (y.name, y.matrix, y.model));
        }
    }
}

/// An effect or a camera, each alone, changes nothing of what was there: the
/// same nodes and physics, and in the environment where the two sections are.
#[test]
fn an_effect_or_a_camera_alone_makes_it_v19_and_leaves_the_rest() {
    let before = bake(&turned());
    let nodes = |b: &[u8]| {
        let end = b.len() - data_table_len(b);
        b[end - 3 * trino_core::scene::TSCN_NODE_BYTES..end].to_vec()
    };
    for (with, effects, cameras) in [
        (with_fire(turned()), 1, 0),
        (with_eye(turned()), 0, 1),
        (with_eye(with_fire(turned())), 1, 1),
    ] {
        let blob = bake(&with);
        assert_eq!(version(&blob), TSCN_TABLES_VERSION);
        assert_eq!(physics_bytes(&blob), physics_bytes(&before));
        assert!(nodes(&blob) == nodes(&before));
        let baked = BakedScene::parse(blob.leak()).unwrap();
        baked.validate_tables().unwrap();
        let has = (baked.effects().len(), baked.cameras().len());
        assert_eq!(has, (effects, cameras));
        assert_eq!(baked.effects().of(0).is_some(), effects == 1);
        assert_eq!(baked.cameras().of(2).is_some(), cameras == 1);
    }
}
