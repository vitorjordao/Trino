//! What a prefab instance changes in its copy (issue #175, ADR 0092): a prop
//! by its key, a part's place, its shadow, its collider; and what an instance
//! written before that still bakes to.

use trino_core::{BakedScene, Vec3};
use trino_scene::{Library, Prefab, PropValue, Scene, ShadowCastDef, ShapeDef, bake, resolve};

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/golden/prefab_v8_instance.tscn"
);

/// A prefab and a scene as the engine wrote them before these overrides.
const PREFAB_V8: &str = r#"(version: 8, root: (name: "post", children: [
    (name: "arm", transform: (pos: (0.0, 2.0, 0.5), rot: (0.0, 30.0, 0.0), scale: (1.0, 1.0, 1.0)),
        model: Some((path: "models/arm")),
        shadow: Some((cast: Blob, radius: 0.4)),
        collider: Some((shape: Box(size: (1.0, 0.2, 0.2)))),
        props: Some((kind: "swing", fields: [
            (key: "reach", value: F32(2.0)),
            (key: "times", value: I32(3)),
        ])),
        children: [(name: "lamp", model: Some((path: "models/lamp")))]),
]))"#;
const SCENE_V10: &str = r#"(version: 10, name: "s", entities: [
    (name: "a", prefab: Some((path: "prefabs/post", overrides: [
        (target: "arm", tint: Some((10, 20, 30, 255)), props: [(key: "reach", value: F32(3.5))]),
        (target: "arm/lamp", visible: Some(false)),
    ]))),
    (name: "b", transform: (pos: (4.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
        prefab: Some((path: "prefabs/post"))),
])"#;

fn library() -> Library {
    let mut lib = Library::default();
    lib.prefabs
        .insert("prefabs/post".into(), Prefab::from_ron(PREFAB_V8).unwrap());
    lib
}

/// The bytes were written by the engine at commit `2f0fcfed`, before an
/// instance could change more than a material, a tint, `visible` and `props`
/// (`TRINO_WRITE_GOLDEN=1` writes them: only on such a checkout).
#[test]
fn a_scene_and_a_prefab_from_before_bake_the_same_bytes() {
    let scene = Scene::from_ron(SCENE_V10).unwrap();
    let (blob, warnings) = bake::to_tscn(&scene, &library());
    assert!(warnings.is_empty(), "{warnings:?}");
    if std::env::var("TRINO_WRITE_GOLDEN").is_ok() {
        std::fs::write(GOLDEN, &blob).unwrap();
    }
    assert!(blob == std::fs::read(GOLDEN).unwrap(), "the bytes changed");
    assert!(BakedScene::parse(blob.leak()).is_ok());
}

fn scene(overrides: &str) -> Scene {
    Scene::from_ron(&format!(
        r#"(version: 11, name: "s", entities: [
            (name: "a", prefab: Some((path: "prefabs/post", overrides: [{overrides}]))),
            (name: "b", prefab: Some((path: "prefabs/post"))),
        ])"#
    ))
    .unwrap()
}

/// One key of the props and one child's position: the rest of the part and
/// the other instance stay as the prefab has them.
#[test]
fn an_instance_changes_one_key_and_one_childs_position() {
    let s = scene(
        r#"(target: "arm", transform: (pos: (0.0, 5.0, 0.0)), props: [(key: "reach", value: F32(3.5))])"#,
    );
    let r = resolve(&s, &library(), 0.0);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let arm = |of: &str| {
        let name = format!("{of}/post/arm");
        r.items.iter().find(|i| i.name == name).unwrap()
    };
    let (a, b) = (arm("a"), arm("b"));
    let reach = |i: &trino_scene::DrawItem| i.props.as_ref().unwrap().get("reach").cloned();
    assert_eq!(reach(a), Some(PropValue::F32(3.5)));
    assert_eq!(reach(b), Some(PropValue::F32(2.0)));
    let times = |i: &trino_scene::DrawItem| i.props.as_ref().unwrap().get("times").cloned();
    assert_eq!(times(a), Some(PropValue::I32(3)));
    let at = |i: &trino_scene::DrawItem| i.matrix.transform_point(Vec3::ZERO);
    assert_eq!((at(a).y, at(b).y), (5.0, 2.0));
    // The turn is still the prefab's.
    let ahead =
        |i: &trino_scene::DrawItem| i.matrix.transform_point(Vec3::new(0.0, 0.0, 1.0)) - at(i);
    let off = ahead(a) - ahead(b);
    assert!(off.dot(off) < 1e-10);
}

/// Each of the three can be the instance's own, and its shadow and collider.
#[test]
fn an_instance_has_its_own_turn_scale_shadow_and_collider() {
    let s = scene(
        r#"(target: "arm", transform: (rot: (0.0, 90.0, 0.0), scale: (2.0, 2.0, 2.0)),
            shadow: Some((cast: None, receive: true)),
            collider: Some(Replace((shape: Sphere(radius: 0.7), trigger: true)))),
           (target: "arm/lamp", collider: Some(Replace((shape: Auto))))"#,
    );
    let (root, missing) = library()
        .expand(s.entities[0].prefab.as_ref().unwrap())
        .unwrap();
    assert!(missing.is_empty());
    let arm = &root.children[0];
    assert_eq!(arm.transform.pos, [0.0, 2.0, 0.5], "the prefab's");
    assert_eq!(arm.transform.rot, [0.0, 90.0, 0.0]);
    assert_eq!(arm.transform.scale, [2.0; 3]);
    let sh = arm.shadow.as_ref().unwrap();
    assert!(sh.receive && sh.cast == ShadowCastDef::None);
    let col = arm.collider.as_ref().unwrap();
    assert!(col.trigger && col.shape == ShapeDef::Sphere { radius: 0.7 });
    assert!(arm.children[0].collider.is_some(), "a part that had none");

    let s = scene(r#"(target: "arm", collider: Some(Remove))"#);
    let r = resolve(&s, &library(), 0.0);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let with = |of: &str| {
        let name = format!("{of}/post/arm");
        r.items
            .iter()
            .find(|i| i.name == name)
            .unwrap()
            .collider
            .is_some()
    };
    assert_eq!((with("a"), with("b")), (false, true));
}

/// What an instance changes in a part the prefab lost, a key it lost, or a
/// collider that is gone: each is said, by the instance's name.
#[test]
fn a_stale_override_is_reported() {
    let s = scene(
        r#"(target: "leg", transform: (pos: (0.0, 5.0, 0.0))),
           (target: "arm", props: [(key: "gone", value: F32(1.0))]),
           (target: "arm/lamp", collider: Some(Remove))"#,
    );
    let r = resolve(&s, &library(), 0.0);
    for want in ["leg", "gone", "override of `arm/lamp` removes its collider"] {
        let said = r
            .warnings
            .iter()
            .any(|w| w.starts_with("a") && w.contains(want));
        assert!(said, "{want}: {:?}", r.warnings);
    }
    assert_eq!(r.warnings.len(), 3, "{:?}", r.warnings);
}

/// The text of every new field survives a save, and an override written
/// before them is written as it was.
#[test]
fn the_overrides_round_trip() {
    let s = scene(
        r#"(target: "arm", transform: (pos: (0.0, 5.0, 0.0), scale: (1.0, 2.0, 1.0)),
            shadow: Some((cast: Blob, radius: 0.2)), collider: Some(Remove)),
           (target: "arm/lamp", collider: Some(Replace((shape: Sphere(radius: 0.7)))))"#,
    );
    assert_eq!(Scene::from_ron(&s.to_ron()).unwrap(), s);
    let old = scene(r#"(target: "arm", visible: Some(false))"#).to_ron();
    for new in ["shadow", "collider"] {
        assert!(!old.contains(new), "{old}");
    }
    // An engine from before them refuses the file instead of dropping them.
    assert!(old.contains("version: 11"));
}
