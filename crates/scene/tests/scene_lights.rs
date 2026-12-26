//! An entity's `light` (issue #176, ADR 0088): RON, `scene check`'s words,
//! the TSCN of a scene with lights and of one without, the exported code.

use trino_core::scene::{
    SceneError, TSCN_ACCESS_BYTES, TSCN_BASE_VERSION, TSCN_ENV_V16_BYTES, TSCN_HEADER,
    TSCN_LIGHTS_VERSION, TSCN_NODE_BYTES, TSCN_PHYSICS_BYTES, TscnView,
};
use trino_core::{
    BakedScene, Caps, LampShadow, LightKind, LightPicker, LightSource, LightView, Mat34,
    SceneLights, Vec3, node_lights,
};
use trino_scene::{
    Entity, LampShadowDef, Library, LightComponent, LightKindDef, LinearLightDef, ModelComponent,
    PropValue, PropsComponent, Scene, Target, bake, codegen, resolve, resolve_for,
};

/// A marker with nothing, a lamp post, its bulb, a spot, a hidden lamp.
fn scene() -> Scene {
    let mut s = Scene::new("lamps");
    s.environment.linear_light = Some(ron_linear());
    s.entities
        .push(Entity::new("post").with_model(ModelComponent::new("models/post")));
    let mut bulb = Entity::new("bulb").at([0.0, 2.0, 0.0]);
    bulb.light = Some(LightComponent {
        color: [255, 160, 60],
        intensity: 1.5,
        radius: 4.0,
        ..LightComponent::default()
    });
    s.entities[0].transform.pos = [3.0, 0.0, 1.0];
    s.entities[0].children.push(bulb);
    s.entities
        .push(Entity::new("rock").with_model(ModelComponent::new("models/rock")));
    let mut spot = Entity::new("spot").at([0.0, 5.0, 0.0]);
    spot.transform.rot = [90.0, 0.0, 0.0];
    spot.light = Some(LightComponent {
        shadow: Some(LampShadowDef {
            strength: 0.75,
            softness: 90,
            ..LampShadowDef::default()
        }),
        ..LightComponent::spot()
    });
    s.entities.push(spot);
    let mut off = Entity::new("off");
    off.light = Some(LightComponent::default());
    off.visible = false;
    s.entities.push(off);
    s
}

fn ron_linear() -> LinearLightDef {
    let s = Scene::from_ron("(version: 9, name: \"l\", environment: (linear_light: Some(())))");
    s.unwrap().environment.linear_light.unwrap()
}

fn baked(s: &Scene, target: Target) -> (&'static [u8], BakedScene) {
    let (blob, warnings) = bake::to_tscn_for(s, &Library::default(), target);
    assert!(warnings.is_empty(), "{warnings:?}");
    let blob: &'static [u8] = blob.leak();
    (blob, BakedScene::parse(blob).unwrap())
}

fn version(blob: &[u8]) -> u16 {
    u16::from_le_bytes([blob[4], blob[5]])
}

fn no_ids(l: impl Iterator<Item = LightSource>) -> Vec<LightSource> {
    l.map(|s| LightSource { id: 0, ..s }).collect()
}

#[test]
fn a_file_says_only_what_it_changes_and_round_trips() {
    let text = r#"(version: 10, name: "l", entities: [
        (name: "a", light: Some(())),
        (name: "b", light: Some((kind: Spot(inner: 10.0, outer: 25.0), radius: 9.0,
            shadow: Some((strength: 0.5))))),
        (name: "c"),
    ])"#;
    let s = Scene::from_ron(text).unwrap();
    assert_eq!(s.entities[0].light, Some(LightComponent::default()));
    let b = s.entities[1].light.clone().unwrap();
    assert_eq!(
        b.kind,
        LightKindDef::Spot {
            inner: 10.0,
            outer: 25.0
        }
    );
    assert_eq!((b.radius, b.color, b.intensity), (9.0, [255; 3], 1.0));
    assert_eq!(b.shadow.unwrap().strength, 0.5);
    let again = Scene::from_ron(&s.to_ron()).unwrap();
    for (a, b) in s.entities.iter().zip(&again.entities) {
        assert_eq!(a.light, b.light, "{}", a.name);
    }
    assert_eq!(
        scene().to_ron().matches("light: Some(").count(),
        4,
        "with linear_light's"
    );
    let bare = Scene::from_ron(&Scene::new("x").to_ron()).unwrap();
    assert!(
        !bare.to_ron().contains("light: Some("),
        "nothing for the others"
    );
    // A field this version doesn't know is an error, not a dark lamp.
    assert!(Scene::from_ron(&text.replace("radius", "range")).is_err());
}

/// A v9 file loads as it did, and says v10 when it is written again.
#[test]
fn a_v9_scene_is_read_the_same() {
    let now = r#"(version: 10, name: "l", entities: [
        (id: 1, name: "a", model: Some((path: "models/box")), tags: ["x"])])"#;
    let then = now.replace("version: 10", "version: 9");
    let (now, then) = (
        Scene::from_ron(now).unwrap(),
        Scene::from_ron(&then).unwrap(),
    );
    assert_eq!(then.to_ron(), now.to_ron());
    assert!(then.to_ron().contains("version: 11"));
    let lib = Library::default();
    assert_eq!(bake::to_tscn(&then, &lib).0, bake::to_tscn(&now, &lib).0);
}

#[test]
fn numbers_that_light_nothing_are_said() {
    let mut s = Scene::new("bad");
    let mut e = Entity::new("lamp");
    e.light = Some(LightComponent {
        kind: LightKindDef::Spot {
            inner: 40.0,
            outer: 30.0,
        },
        radius: 0.0,
        intensity: f32::NAN,
        shadow: Some(LampShadowDef {
            strength: 2.0,
            ..LampShadowDef::default()
        }),
        ..LightComponent::default()
    });
    s.entities.push(e);
    let said = resolve(&s, &Library::default(), 0.0).warnings;
    for want in [
        "radius 0",
        "intensity NaN",
        "40 and 30",
        "strength 2",
        "linear_light",
    ] {
        assert!(
            said.iter()
                .any(|w| w.starts_with("lamp:") && w.contains(want)),
            "{want}: {said:?}"
        );
    }
    assert_eq!(said.len(), 5);
    // What the runtime gets is still numbers.
    let l = resolve(&s, &Library::default(), 0.0).items[0]
        .light
        .unwrap();
    assert_eq!(
        (l.light.radius, l.light.intensity, l.shadow.strength),
        (0.0, 0.0, 1.0)
    );
    let LightKind::Spot { inner, outer, .. } = l.light.kind else {
        panic!("a spot")
    };
    assert_eq!((inner, outer), (30f32.to_radians(), 30f32.to_radians()));
    // And its blob is whole: a lamp that lights nothing is not damage.
    baked_with_warnings(&s).validate_lights().unwrap();
}

fn baked_with_warnings(s: &Scene) -> BakedScene {
    let (blob, _) = bake::to_tscn(s, &Library::default());
    BakedScene::parse(blob.leak()).unwrap()
}

/// The editor's and the scene player's lights, the baked blob's and the
/// exported code's are the same, on the same nodes.
#[test]
fn the_blob_holds_the_lights_the_resolve_has() {
    let s = scene();
    let (blob, b) = baked(&s, Target::Pc);
    assert_eq!(version(blob), TSCN_LIGHTS_VERSION);
    b.validate_lights().unwrap();
    let nodes: Vec<_> = b.nodes().collect();
    let resolved = resolve(&s, &Library::default(), 0.0);
    let want = no_ids(resolved.light_sources(u64::MAX));
    assert_eq!(want.len(), 2, "the hidden lamp is not exported");
    let got: Vec<_> = node_lights(&nodes, b.lights(), &Mat34::IDENTITY, u64::MAX).collect();
    assert_eq!(no_ids(got.iter().copied()), want);
    // On the nodes that carry them, and in the world.
    let names: Vec<&str> = got.iter().map(|l| nodes[l.id as usize].name).collect();
    assert_eq!(names, ["post/bulb", "spot"]);
    assert_eq!(want[0].light.pos, Vec3::new(3.0, 2.0, 1.0));
    let LightKind::Spot { dir, inner, outer } = want[1].light.kind else {
        panic!("a spot")
    };
    assert!(
        (dir.y + 1.0).abs() < 1e-3 && dir.z.abs() < 1e-2,
        "{dir:?}: down"
    );
    assert_eq!((inner, outer), (20f32.to_radians(), 30f32.to_radians()));
    assert_eq!(
        (want[1].shadow.strength, want[1].shadow.softness),
        (0.75, 90)
    );
    assert_eq!(want[0].shadow, LampShadow::NONE);
    // Its nodes are v15's otherwise: the same blob but the pointer.
    let mut dark = s.clone();
    dark.entities[0].children[0].light = None;
    dark.entities[2].light = None;
    // (An entity that is only a light is not exported without it.)
    let (_, d) = baked(&dark, Target::Pc);
    assert!(d.lights().is_empty());
}

#[test]
fn a_scene_without_lights_keeps_its_version_and_has_none() {
    let mut s = scene();
    s.entities[0].children.clear();
    s.entities.truncate(2);
    let (blob, b) = baked(&s, Target::Pc);
    assert_eq!(version(blob), TSCN_BASE_VERSION);
    b.validate_lights().unwrap();
    assert!(b.lights().is_empty());
    assert!(b.nodes().all(|n| n.light == 0));
}

/// Beside the other sections, whose places do not move.
#[test]
fn it_lives_beside_props_and_materials() {
    let mut s = scene();
    s.entities[1].props = Some(PropsComponent::new("k").with("n", PropValue::I32(7)));
    let m = s.entities[1].model.as_mut().unwrap();
    m.materials = vec!["".into(), "".into()];
    let (blob, b) = baked(&s, Target::Pc);
    b.validate_lights().unwrap();
    b.validate_surfaces().unwrap();
    assert_eq!(b.lights().len(), 2);
    let rock = b.nodes().position(|n| n.name == "rock").unwrap();
    let props = b.props(rock).unwrap();
    assert_eq!(props.get_i32("n"), Some(7));
    TscnView::parse(blob).unwrap().validate_lights().unwrap();
}

#[test]
fn a_damaged_section_is_refused_and_lights_nothing_wrong() {
    let (blob, b) = baked(&scene(), Target::Pc);
    let SceneLights::Packed(records) = b.lights() else {
        panic!("packed")
    };
    // Where a node's word is, and the records.
    let word_of = |node: usize| {
        let glow = TSCN_NODE_BYTES - TSCN_ACCESS_BYTES - TSCN_PHYSICS_BYTES - 2;
        TSCN_HEADER + TSCN_ENV_V16_BYTES + node * TSCN_NODE_BYTES + glow
    };
    assert_eq!((blob[word_of(1)], blob[word_of(3)]), (1, 2));
    let at = records.as_ptr() as usize - blob.as_ptr() as usize;
    let broken = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut v = blob.to_vec();
        f(&mut v);
        BakedScene::parse(v.leak()).unwrap()
    };
    let bad = [
        broken(&|v| v[at - 4] = 200),
        broken(&|v| v[at] = 250),
        broken(&|v| v[at + 4] = 9),
        broken(&|v| v[at + 40..at + 44].copy_from_slice(&0u32.to_le_bytes())),
        broken(&|v| v[at + 16..at + 20].copy_from_slice(&f32::NAN.to_le_bytes())),
        // A negative reach, a negative strength of the light, an inner cone
        // past the outer one (the spot is the second record).
        broken(&|v| v[at + 16..at + 20].copy_from_slice(&(-4.0f32).to_le_bytes())),
        broken(&|v| v[at + 12..at + 16].copy_from_slice(&(-1.0f32).to_le_bytes())),
        broken(&|v| v[at + 60..at + 64].copy_from_slice(&0.9f32.to_le_bytes())),
        // A node that names another's light, and one that names none.
        broken(&|v| v[word_of(1)] = 2),
        broken(&|v| v[word_of(3)] = 0),
    ];
    for (i, b) in bad.iter().enumerate() {
        assert_eq!(b.validate_lights(), Err(SceneError::BadLights), "{i}");
        assert_eq!(
            b.view().validate_lights(),
            Err(SceneError::BadLights),
            "{i}"
        );
        let nodes: Vec<_> = b.nodes().collect();
        let mut p = LightPicker::new();
        let sources = node_lights(&nodes, b.lights(), &Mat34::IDENTITY, u64::MAX);
        p.pick(&LightView::around(Vec3::ZERO), &Caps::PC, 0.1, sources);
        assert!(p.lights().iter().all(|l| l.radius.is_finite()), "{i}");
    }
    assert!(bad[0].lights().is_empty(), "a count past its bytes");
}

/// A lamp left out on a platform is not in its scene.
#[test]
fn a_platform_that_leaves_the_entity_out_has_no_light() {
    let text = r#"(version: 10, name: "l", entities: [
        (name: "a", light: Some(())),
        (name: "b", light: Some(()), platforms: (n64: Some((disabled: true)))),
    ])"#;
    let s = Scene::from_ron(text).unwrap();
    let count = |t| {
        resolve_for(&s, &Library::default(), 0.0, t)
            .light_sources(u64::MAX)
            .count()
    };
    assert_eq!((count(Target::Pc), count(Target::N64)), (2, 1));
    assert_eq!(baked(&s, Target::N64).1.lights().len(), 1);
}

#[test]
fn the_exported_code_names_every_light() {
    let (code, warnings) = codegen::to_rust(&scene(), &Library::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    let table = code.split("pub static LIGHTS").nth(1).expect("the table");
    assert_eq!(table.matches("trino_core::SceneLight {").count(), 2);
    assert!(
        table.contains("node: 1,") && table.contains("node: 3,"),
        "{table}"
    );
    let of: Vec<&str> = code
        .lines()
        .filter_map(|l| l.strip_prefix("        light: ")?.strip_suffix(','))
        .filter(|l| l.len() < 3)
        .collect();
    assert_eq!(of, ["0", "1", "0", "2"]);
    let (code, _) = codegen::to_rust(&Scene::new("none"), &Library::default());
    assert!(code.contains("pub static LIGHTS: trino_core::SceneLights"));
}

/// The fuzz corpus starts from this scene
/// (`TRINO_WRITE_SEED=<dir> cargo test -p trino-scene --test scene_lights`
/// writes it again): `fuzz/seeds/tscn/lights_v16`.
#[test]
fn the_fuzz_seed_is_this_scene() {
    let (blob, _) = baked(&scene(), Target::Pc);
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::Path::new(&dir).join("lights_v16"), blob).unwrap();
        return;
    }
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn/lights_v16"
    );
    assert!(std::fs::read(seed).unwrap() == blob, "write the seed again");
}
