//! `uv_scroll`, `decal` and `wrap` (issue #186, ADR 0066) from a material
//! file to the draw: RON, the library's check, the exported code, the TSCN
//! of a node's own params and of its submesh surfaces.

use trino_core::scene::{TSCN_SURFACES_VERSION, TSCN_TEXTURE_VERSION};
use trino_core::{BakedScene, DrawFlags, UvScroll};
use trino_scene::{
    Entity, Library, MaterialDef, ModelComponent, Scene, ShadowComponent, WaterDef, WrapDef, bake,
    codegen, resolve,
};

fn belt() -> MaterialDef {
    MaterialDef {
        texture: Some("sprites/belt".into()),
        uv_scroll: (0.5, -1.25),
        wrap: WrapDef::Clamp,
        decal: true,
        ..MaterialDef::default()
    }
}

/// An entity with `material` as its own, and one with it on a submesh.
fn scene(material: MaterialDef) -> (Scene, Library) {
    let mut lib = Library::default();
    lib.materials.insert("materials/belt".into(), material);
    let mut s = Scene::new("s");
    s.entities.push(Entity::new("a").with_model(ModelComponent {
        material: Some("materials/belt".into()),
        ..ModelComponent::new("models/a")
    }));
    s.entities.push(Entity::new("b").with_model(ModelComponent {
        materials: vec!["materials/belt".into(), "".into()],
        ..ModelComponent::new("models/b")
    }));
    (s, lib)
}

#[test]
fn ron_round_trips_and_the_defaults_write_nothing() {
    let ron = belt().to_ron();
    for line in ["uv_scroll: (0.5, -1.25)", "wrap: Clamp", "decal: true"] {
        assert!(ron.contains(line), "{line}: {ron}");
    }
    assert_eq!(MaterialDef::from_ron(&ron).unwrap(), belt());
    let plain = MaterialDef::default().to_ron();
    for word in ["scroll", "wrap", "decal"] {
        assert!(!plain.contains(word), "{word}: {plain}");
    }
    let p = MaterialDef::from_ron("(version: 1)").unwrap().params(None);
    assert_eq!((p.flags, p.uv_scroll), (DrawFlags::NONE, UvScroll::NONE));
    let p = belt().params(None);
    assert_eq!(p.flags, DrawFlags::DECAL.with(DrawFlags::CLAMP));
    assert_eq!(p.uv_scroll.get(), [0.5, -1.25]);
}

#[test]
fn what_the_engine_cannot_do_is_a_problem_of_the_file() {
    for bad in [(32.5, 0.0), (0.0, -40.0), (f32::NAN, 0.0)] {
        let def = MaterialDef {
            uv_scroll: bad,
            ..MaterialDef::default()
        };
        let p = def.problems();
        assert!(p.iter().any(|p| p.contains("uv_scroll")), "{bad:?}: {p:?}");
    }
    // A picture that stops at its edges and moves runs off its quad.
    let p = belt().problems();
    assert!(p.len() == 1 && p[0].contains("Clamp"), "{p:?}");
    for fine in [
        MaterialDef {
            uv_scroll: (0.0, 0.0),
            ..belt()
        },
        MaterialDef {
            wrap: WrapDef::Repeat,
            ..belt()
        },
    ] {
        assert!(fine.problems().is_empty(), "{:?}", fine.problems());
    }
    let river = MaterialDef {
        water: Some(WaterDef::default()),
        ..belt()
    };
    assert!(river.problems().iter().any(|p| p.contains("water")));
}

#[test]
fn a_scroll_on_a_submesh_is_said_and_the_flags_are_kept() {
    let (s, lib) = scene(belt());
    let r = resolve(&s, &lib, 0.0);
    let said = r.warnings.iter().filter(|w| w.contains("scrolls")).count();
    assert_eq!(said, 1, "{:?}", r.warnings);
    assert_eq!(
        r.items[1].surfaces[0].flags,
        DrawFlags::DECAL.with(DrawFlags::CLAMP)
    );
}

/// The entity's `unshadowed` and its material's marks share one byte: each
/// keeps the others.
#[test]
fn an_unshadowed_entity_keeps_its_materials_marks() {
    let (mut s, lib) = scene(belt());
    let marks = DrawFlags::DECAL.with(DrawFlags::CLAMP);
    for (unshadowed, want) in [
        (true, marks.with(DrawFlags::NO_SHADOW_RECEIVE)),
        (false, marks),
    ] {
        s.entities[0].shadow = Some(ShadowComponent {
            unshadowed,
            ..ShadowComponent::default()
        });
        let r = resolve(&s, &lib, 0.0);
        assert_eq!(r.items[0].params.flags, want, "unshadowed: {unshadowed}");
    }
}

#[test]
fn the_baked_scene_hands_them_to_the_node_and_its_surfaces() {
    for (scroll, wrap, decal) in [
        ((0.5, -1.25), WrapDef::Clamp, true),
        ((-31.999, 31.999), WrapDef::Repeat, false),
        ((0.0, 0.001), WrapDef::Repeat, true),
        ((0.0, 0.0), WrapDef::Clamp, false),
    ] {
        let (s, lib) = scene(MaterialDef {
            uv_scroll: scroll,
            wrap,
            decal,
            ..belt()
        });
        let want = resolve(&s, &lib, 0.0);
        let (blob, _) = bake::to_tscn(&s, &lib);
        let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
        assert_eq!(baked.node(0).params, want.items[0].params, "{scroll:?}");
        let set = baked.node(1).submesh_surfaces().unwrap();
        assert_eq!(set.as_slice(), want.items[1].surfaces.as_slice());
    }
    // Water keeps its own block whatever the material says beside it.
    let (s, lib) = scene(MaterialDef {
        water: Some(WaterDef::default()),
        ..belt()
    });
    let (blob, _) = bake::to_tscn(&s, &lib);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    let p = baked.node(0).params;
    assert_eq!(p.water, Some(WaterDef::default().core()));
    assert_eq!(p.uv_scroll, UvScroll::NONE);
}

#[test]
fn a_scene_with_any_is_one_an_older_reader_refuses() {
    let off = MaterialDef {
        uv_scroll: (0.0, 0.0),
        wrap: WrapDef::Repeat,
        decal: false,
        ..belt()
    };
    let version = |b: &[u8]| u16::from_le_bytes([b[4], b[5]]);
    // What it was without them: `tscn_ladder.rs` and the goldens hold the
    // bytes of each lower version.
    let (s, lib) = scene(off.clone());
    let before = bake::to_tscn(&s, &lib).0;
    assert_eq!(version(&before), TSCN_SURFACES_VERSION);
    let decal = MaterialDef {
        decal: true,
        ..off.clone()
    };
    let clamp = MaterialDef {
        wrap: WrapDef::Clamp,
        ..off.clone()
    };
    let scroll = MaterialDef {
        uv_scroll: (0.0, 0.25),
        ..off
    };
    // On a node alone, and on a submesh's surface alone, which cannot scroll.
    for (material, surface) in [(decal, true), (clamp, true), (scroll, false)] {
        let (both, lib) = scene(material);
        assert_eq!(bake::to_tscn(&both, &lib).0.len(), before.len());
        for (kept, new) in [(0, true), (1, surface)] {
            let mut s = both.clone();
            s.entities.remove(1 - kept);
            let v = version(&bake::to_tscn(&s, &lib).0);
            assert_eq!(v == TSCN_TEXTURE_VERSION, new, "entity {kept}: v{v}");
        }
    }
}

/// `TRINO_WRITE_SEED=<dir>` writes the fuzz seed `tscn` starts from for v14:
/// `fuzz/seeds/tscn/texture_v14`.
#[test]
fn the_fuzz_seed_is_a_v14_scene() {
    let (s, lib) = scene(belt());
    let blob = bake::to_tscn(&s, &lib).0;
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::Path::new(&dir).join("texture_v14"), &blob).unwrap();
        return;
    }
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn/texture_v14"
    );
    assert!(std::fs::read(seed).unwrap() == blob, "{seed} is stale");
}

#[test]
fn the_exported_code_writes_them() {
    let (s, lib) = scene(belt());
    let (code, _) = codegen::to_rust(&s, &lib);
    assert!(code.contains(
        "            flags: DrawFlags(3),\n            uv_scroll: UvScroll([512, -1280]),\n"
    ));
    assert!(code.contains("metal: 0, flags: DrawFlags(3), layers: "));
    assert!(code.contains("metal: 0, flags: DrawFlags(0), layers: "));
}
