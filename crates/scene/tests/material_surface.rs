//! `emissive_strength` and `metal` (issue #186, ADR 0065) from a material
//! file to the draw: RON, the library's check, the exported code, and the
//! TSCN of a node's own params and of its submesh surfaces.

use trino_core::scene::{
    TSCN_ENV_V12_BYTES, TSCN_HEADER, TSCN_MATERIAL_VERSION, TSCN_SURFACES_VERSION,
};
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
fn a_scene_with_either_is_one_an_older_reader_refuses() {
    let version = |b: &[u8]| u16::from_le_bytes([b[4], b[5]]);
    let plain = MaterialDef {
        emissive_strength: 1.0,
        metal: 0,
        ..lamp()
    };
    let (s, lib) = scene(plain.clone());
    let before = bake(&s, &lib);
    // What `main` wrote, byte for byte (`tscn_ladder.rs`, `no_props_golden.rs`
    // and `submesh_materials.rs` hold the bytes of each lower version).
    assert_eq!(version(&before), TSCN_SURFACES_VERSION);
    for (strength, metal) in [(4.0, 0), (1.0, 0x5A), (0.0, 0), (1.0, 1)] {
        let with = MaterialDef {
            emissive_strength: strength,
            metal,
            ..plain.clone()
        };
        let (both, lib) = scene(with);
        // On the node alone, and on a submesh's surface alone.
        for kept in 0..2 {
            let mut s = both.clone();
            s.entities.remove(1 - kept);
            let blob = bake(&s, &lib);
            assert_eq!(version(&blob), TSCN_MATERIAL_VERSION, "{strength} {metal}");
        }
        // The nodes differ from the plain scene's in their own two bytes only.
        let blob = bake(&both, &lib);
        assert_eq!(blob.len(), before.len());
        let nodes = TSCN_HEADER + TSCN_ENV_V12_BYTES..;
        let moved = before[nodes.clone()]
            .iter()
            .zip(&blob[nodes])
            .filter(|(a, b)| a != b)
            .count();
        assert!((2..=5).contains(&moved), "{moved} bytes moved");
    }
}

/// `TRINO_WRITE_SEED=<dir>` writes the fuzz seed `tscn` starts from for v13:
/// `fuzz/seeds/tscn/material_v13`.
#[test]
fn the_fuzz_seed_is_a_v13_scene() {
    let (s, lib) = scene(lamp());
    let blob = bake(&s, &lib);
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::Path::new(&dir).join("material_v13"), &blob).unwrap();
        return;
    }
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn/material_v13"
    );
    assert!(std::fs::read(seed).unwrap() == blob, "{seed} is stale");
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
