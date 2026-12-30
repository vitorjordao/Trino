//! Stylized toon shading in `material.ron`, resolved scenes, TSCN v20 and
//! exported Rust code (issue #400, ADR 0115).

use trino_core::scene::{BakedScene, TSCN_TOON_VERSION};
use trino_core::{Color, HullOutline, OutlineWidth, Ramp, RampBias, ToonSurface};
use trino_scene::{
    Entity, HullOutlineDef, Library, MaterialDef, ModelComponent, OutlineWidthDef, RampBiasDef,
    RampDef, Scene, Target, bake, codegen, resolve_for,
};

#[test]
fn material_ron_parses_and_roundtrips_bare_ramp_and_outline_with_hex_colors() {
    let text = r##"(
        version: 1,
        ramp: (shade: "#b98a8f", at: 0.45, soft: 0.03, bias: Vertex),
        outline: (color: "#2a1c20", px: 1.5, width: Vertex),
    )"##;
    let m = MaterialDef::from_ron(text).unwrap();
    let r = m.ramp.expect("ramp parsed");
    assert_eq!(r.shade, [0xb9, 0x8a, 0x8f]);
    assert_eq!(r.at, 0.45);
    assert_eq!(r.soft, 0.03);
    assert_eq!(r.bias, RampBiasDef::Vertex);

    let o = m.outline.expect("outline parsed");
    assert_eq!(o.color, [0x2a, 0x1c, 0x20]);
    assert_eq!(o.px, 1.5);
    assert_eq!(o.width, OutlineWidthDef::Vertex);
    assert_eq!(o.min_px, HullOutline::DEFAULT.min_px);
    assert_eq!(o.max_px, HullOutline::DEFAULT.max_px);

    // Round-trip writes bare values (no `Some(...)`) and hex colors.
    let saved = m.to_ron();
    assert!(!saved.contains("Some("), "{saved}");
    assert!(saved.contains("\"#b98a8f\""), "{saved}");
    assert!(saved.contains("\"#2a1c20\""), "{saved}");
    let again = MaterialDef::from_ron(&saved).unwrap();
    assert_eq!(again, m);

    // Plain default material writes neither key.
    let plain = MaterialDef::default().to_ron();
    assert!(
        !plain.contains("ramp") && !plain.contains("outline"),
        "{plain}"
    );

    // Tuple RGB syntax is accepted too, and unknown fields are rejected.
    let tup = MaterialDef::from_ron("(version: 1, ramp: (shade: (10, 20, 30)))").unwrap();
    assert_eq!(tup.ramp.unwrap().shade, [10, 20, 30]);
    assert!(MaterialDef::from_ron("(version: 1, ramp: (bogus: 1))").is_err());
    assert!(MaterialDef::from_ron("(version: 1, outline: (color: \"nothex\"))").is_err());
}

#[test]
fn material_problems_catch_out_of_range_and_conflicts() {
    let bad = MaterialDef {
        ramp: Some(RampDef {
            at: 1.5,
            soft: -0.1,
            ..RampDef::default()
        }),
        outline: Some(HullOutlineDef {
            px: -1.0,
            min_px: 3.0,
            max_px: 1.0,
            ..HullOutlineDef::default()
        }),
        ..MaterialDef::default()
    };
    let p = bad.problems();
    assert!(p.iter().any(|s| s.contains("ramp at")), "{p:?}");
    assert!(p.iter().any(|s| s.contains("ramp soft")), "{p:?}");
    assert!(p.iter().any(|s| s.contains("outline px")), "{p:?}");
    assert!(p.iter().any(|s| s.contains("max_px")), "{p:?}");
}

fn scene_with_toon() -> (Scene, Library) {
    let mut lib = Library::default();
    lib.materials.insert(
        "materials/cel".into(),
        MaterialDef {
            ramp: Some(RampDef {
                shade: [0xb9, 0x8a, 0x8f],
                at: 0.45,
                soft: 0.03,
                bias: RampBiasDef::Vertex,
            }),
            outline: Some(HullOutlineDef {
                color: [0x2a, 0x1c, 0x20],
                px: 1.5,
                width: OutlineWidthDef::Vertex,
                ..HullOutlineDef::default()
            }),
            ..MaterialDef::default()
        },
    );
    let mut s = Scene::new("toon_test");
    s.entities
        .push(Entity::new("hero").with_model(ModelComponent {
            path: "models/hero".into(),
            material: Some("materials/cel".into()),
            ..ModelComponent::new("models/hero")
        }));
    (s, lib)
}

#[test]
fn pc_and_web_bake_tscn_v20_toon_and_consoles_stay_plain() {
    let (s, lib) = scene_with_toon();
    let want = ToonSurface {
        ramp: Some(Ramp {
            shade: Color::rgb(0xb9, 0x8a, 0x8f),
            at: 0.45,
            soft: 0.03,
            bias: RampBias::Vertex,
        }),
        outline: Some(HullOutline {
            color: Color::rgb(0x2a, 0x1c, 0x20),
            px: 1.5,
            width: OutlineWidth::Vertex,
            ..HullOutline::DEFAULT
        }),
    };

    for target in [Target::Pc, Target::Web] {
        let r = resolve_for(&s, &lib, 0.0, target);
        assert_eq!(r.items[0].toon, Some(want));
        let (blob, warns) = bake::to_tscn_for(&s, &lib, target);
        assert!(warns.is_empty(), "{warns:?}");
        let ver = u16::from_le_bytes([blob[4], blob[5]]);
        assert_eq!(ver, TSCN_TOON_VERSION);
        let baked = BakedScene::parse(blob.leak()).unwrap();
        assert_eq!(baked.node(0).toon(), Some(want.quantized()));
        assert!(baked.node(0).liquid().is_none());
        let (code, _) = codegen::to_rust_for(&s, &lib, target);
        assert!(code.contains("SceneNode::toon"), "{code}");
    }

    for target in [Target::N64, Target::N3ds] {
        let r = resolve_for(&s, &lib, 0.0, target);
        assert!(r.items[0].toon.is_none());
        let (blob, _) = bake::to_tscn_for(&s, &lib, target);
        let ver = u16::from_le_bytes([blob[4], blob[5]]);
        assert!(ver < TSCN_TOON_VERSION, "console bumped version to {ver}");
        let baked = BakedScene::parse(blob.leak()).unwrap();
        assert!(baked.node(0).toon().is_none());
        let (code, _) = codegen::to_rust_for(&s, &lib, target);
        assert!(!code.contains("SceneNode::toon"), "{code}");
    }
}
