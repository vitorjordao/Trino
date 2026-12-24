//! `emissive_strength` and `metal` (issue #186, ADR 0065) from a material
//! file to the draw: RON, the library's check, the exported code, and the
//! TSCN of a node's own params and of its submesh surfaces.

use trino_core::{BakedScene, EmissiveStrength};
use trino_scene::{Entity, Library, MaterialDef, ModelComponent, Scene, bake, codegen, resolve};

fn lamp() -> MaterialDef {
    MaterialDef {
        tint: [20, 30, 40, 90],
        emissive: [255, 120, 10],
        emissive_strength: 4.0,
        metal: 0xA5,
        gloss: 77,
        filter: trino_scene::FilterDef::Point,
        ..MaterialDef::default()
    }
}

fn scene(material: MaterialDef) -> (Scene, Library) {
    let mut lib = Library::default();
    lib.materials.insert("materials/lamp".into(), material);
    lib.materials
        .insert("materials/plain".into(), MaterialDef::default());
    let mut s = Scene::new("s");
    s.entities.push(Entity::new("a").with_model(ModelComponent {
        material: Some("materials/lamp".into()),
        ..ModelComponent::new("models/a")
    }));
    s.entities.push(Entity::new("b").with_model(ModelComponent {
        materials: vec!["materials/lamp".into(), "materials/plain".into()],
        ..ModelComponent::new("models/b")
    }));
    (s, lib)
}

fn bake(s: &Scene, lib: &Library) -> Vec<u8> {
    let (blob, warnings) = bake::to_tscn(s, lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

#[test]
fn ron_round_trips_and_the_defaults_write_nothing() {
    let ron = lamp().to_ron();
    assert!(ron.contains("emissive_strength: 4.0"), "{ron}");
    assert!(ron.contains("metal: 165"), "{ron}");
    assert_eq!(MaterialDef::from_ron(&ron).unwrap(), lamp());
    let plain = MaterialDef::default().to_ron();
    assert!(
        !plain.contains("strength") && !plain.contains("metal"),
        "{plain}"
    );
    let old = MaterialDef::from_ron("(version: 1, emissive: (9, 8, 7))").unwrap();
    assert_eq!((old.emissive_strength, old.metal), (1.0, 0));
    let p = old.params(None);
    assert_eq!((p.emissive_strength, p.metal), (EmissiveStrength::ONE, 0));
}

#[test]
fn a_strength_out_of_range_is_a_problem_of_the_file() {
    for bad in [-1.0, 16.0, f32::NAN, f32::INFINITY] {
        let def = MaterialDef {
            emissive_strength: bad,
            ..MaterialDef::default()
        };
        let p = def.problems();
        assert!(
            p.iter().any(|p| p.contains("emissive_strength")),
            "{bad}: {p:?}"
        );
    }
    for good in [0.0, 1.0, MaterialDef::STRENGTH_MAX] {
        let def = MaterialDef {
            emissive_strength: good,
            ..MaterialDef::default()
        };
        assert!(def.problems().is_empty(), "{good}");
    }
}

#[test]
fn the_baked_scene_hands_both_fields_to_the_node_and_its_surfaces() {
    for (strength, metal) in [
        (4.0, 0xA5),
        (0.0, 1),
        (15.9375, 255),
        (1.0, 16),
        (1.0625, 0),
    ] {
        let (s, lib) = scene(MaterialDef {
            emissive_strength: strength,
            metal,
            ..lamp()
        });
        let want = resolve(&s, &lib, 0.0);
        let blob = bake(&s, &lib);
        let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
        let node = baked.node(0).params;
        assert_eq!(node.emissive_strength.get(), strength);
        assert_eq!(node.metal, metal);
        // Nothing beside them moved.
        assert_eq!(node, want.items[0].params);
        let set = baked.node(1).submesh_surfaces().unwrap();
        assert_eq!(set.as_slice()[0].emissive_strength.get(), strength);
        assert_eq!(set.as_slice()[0].metal, metal);
        assert_eq!(set.as_slice(), want.items[1].surfaces.as_slice());
    }
}

#[test]
fn a_scene_without_them_bakes_the_bytes_and_version_it_did() {
    let (plain, lib) = scene(MaterialDef {
        emissive_strength: 1.0,
        metal: 0,
        ..lamp()
    });
    let (strong, strong_lib) = scene(lamp());
    let (a, b) = (bake(&plain, &lib), bake(&strong, &strong_lib));
    assert_eq!(
        (a.len(), &a[..8]),
        (b.len(), &b[..8]),
        "same version, same size"
    );
    // Two bytes of the node, four of its surface: metal's two nibbles sit
    // beside the filter and the detail scale, the strength in the alpha the
    // emissive never used.
    let moved = a.iter().zip(&b).filter(|(x, y)| x != y).count();
    assert_eq!(moved, 5);
}

#[test]
fn the_exported_code_writes_both() {
    let (s, lib) = scene(lamp());
    let (code, warnings) = codegen::to_rust(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(code.contains(
        "            emissive_strength: EmissiveStrength(64),\n            metal: 165,\n"
    ));
    assert!(
        code.contains("emissive_strength: EmissiveStrength(64), metal: 165, flags: DrawFlags(0) }")
    );
    assert!(
        code.contains("emissive_strength: EmissiveStrength(16), metal: 0, flags: DrawFlags(0) }")
    );
}
