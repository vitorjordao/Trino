//! The linear-light tier in scene files (ADR 0067): what a file says, what
//! the renderer gets, what `scene export` writes.

use trino_core::lit::{Ambient, LinearLight, LocalFalloff, Reflection, linear};
use trino_core::scene::BakedScene;
use trino_core::{DrawFlags, Vec3};
use trino_scene::{
    Entity, Library, LinearAmbientDef, LinearLightDef, LinearSurroundingsDef, LocalFalloffDef,
    Scene, Target,
};

const SCENE: &str = r#"(
    version: 3,
    name: "lit",
    environment: (
        light: (dir: (0.0, -1.0, 0.0), color: (255, 128, 0), ambient: 0.25, ambient_color: (255, 255, 255)),
        BLOCK
    ),
    entities: [
        (id: 1, name: "box", model: Some((path: "models/box")), shadow: Some((unshadowed: true))),
    ],
)"#;

fn scene(block: &str) -> Scene {
    Scene::from_ron(&SCENE.replace("BLOCK", block)).expect("the scene parses")
}

#[test]
fn a_scene_without_the_block_has_no_tier_and_writes_none() {
    let s = scene("");
    assert_eq!(s.environment.core_linear_light(), None);
    assert!(!s.to_ron().contains("linear_light"));
    let mut e = Entity::new("x");
    e.shadow = Some(Default::default());
    let mut s = s;
    s.entities = vec![e];
    assert!(!s.to_ron().contains("unshadowed"));
}

#[test]
fn an_empty_block_lights_with_the_scenes_light() {
    let env = scene("linear_light: Some(()),").environment;
    let got = env.core_linear_light().expect("on");
    assert_eq!(got, LinearLight::from_light(&env.core_light()));
    // 1 - 0.25 of the sun's color, decoded.
    assert_eq!(got.sun, linear(trino_core::Color::rgb(255, 128, 0)) * 0.75);
    assert_eq!(got.ambient, Ambient::Flat(Vec3::ONE * 0.25));
    let off = scene("linear_light: Some((enabled: false)),").environment;
    assert_eq!(off.core_linear_light(), None);
}

#[test]
fn every_field_reaches_the_renderer_and_survives_a_save() {
    let text = "linear_light: Some((sun: 2.0, ambient: Trilight(sky: (255, 0, 0), \
        equator: (0, 255, 0), ground: (0, 0, 255), intensity: 0.5), \
        falloff: InverseSquare, diffuse: 0.96, shadow_strength: 0.7)),";
    let s = scene(text);
    let got = s.environment.core_linear_light().expect("on");
    assert_eq!(got.sun, linear(trino_core::Color::rgb(255, 128, 0)) * 2.0);
    assert_eq!(
        got.ambient,
        Ambient::Trilight {
            sky: Vec3::new(0.5, 0.0, 0.0),
            equator: Vec3::new(0.0, 0.5, 0.0),
            ground: Vec3::new(0.0, 0.0, 0.5),
        }
    );
    assert_eq!(got.falloff, LocalFalloff::InverseSquare);
    assert_eq!((got.diffuse, got.shadow_strength), (0.96, 0.7));
    let again = Scene::from_ron(&s.to_ron()).expect("its own text parses");
    assert_eq!(again.environment.linear_light, s.environment.linear_light);
    assert!(again.entities[0].shadow.unwrap().unshadowed);
}

/// The bake keeps the mark (TSCN flag bit 20, ADR 0129), so a baked game
/// honors it as the scene player does.
#[test]
fn a_baked_node_keeps_that_it_takes_no_sun_shadow() {
    let s = scene("linear_light: Some(()),");
    let (blob, _) = trino_scene::bake::to_tscn_for(&s, &Library::default(), Target::Pc);
    let baked = BakedScene::parse(blob.leak()).unwrap();
    let node = baked.nodes().next().unwrap();
    assert!(node.params.flags.has(DrawFlags::NO_SHADOW_RECEIVE));
}

#[test]
fn harmonics_keep_their_order() {
    let mut c = [[0.0; 3]; 9];
    for (i, v) in c.iter_mut().enumerate() {
        *v = [i as f32, 0.5, -(i as f32)];
    }
    let mut s = scene("");
    s.environment.linear_light = Some(LinearLightDef {
        ambient: LinearAmbientDef::Sh(c),
        ..Default::default()
    });
    let s = Scene::from_ron(&s.to_ron()).expect("parses");
    let Some(Ambient::Sh(sh)) = s.environment.core_linear_light().map(|l| l.ambient) else {
        panic!("harmonics");
    };
    assert_eq!(sh.c[7], Vec3::new(7.0, 0.5, -7.0));
}

#[test]
fn numbers_no_light_has_light_nothing() {
    let light = trino_core::DEFAULT_LIGHT;
    let got = LinearLightDef {
        sun: Some(f32::NAN),
        diffuse: -1.0,
        shadow_strength: 9.0,
        falloff: LocalFalloffDef::Smooth,
        ..Default::default()
    }
    .core(&light);
    assert_eq!((got.sun, got.diffuse), (Vec3::ZERO, 0.0));
    assert_eq!(got.shadow_strength, 1.0);
}

#[test]
fn the_exported_code_carries_it() {
    let lib = trino_scene::Library::default();
    let export = |s: &Scene| trino_scene::codegen::to_rust_for(s, &lib, Target::Pc).0;
    let none = export(&scene(""));
    assert!(none.contains("pub const LINEAR_LIGHT: Option<LinearLight> = None;"));
    let code = export(&scene(
        "linear_light: Some((sun: 2.0, falloff: InverseSquare)),",
    ));
    assert!(code.contains("sun: Vec3::new(2.0, "), "{code}");
    assert!(code.contains("ambient: Ambient::Flat(Vec3::new(0.25, 0.25, 0.25))"));
    assert!(code.contains("falloff: LocalFalloff::InverseSquare"));
    assert!(code.contains("..LinearLight::DEFAULT"));
    assert!(code.contains("flags: DrawFlags(4)"));
}

#[test]
fn linear_blend_is_its_own_block_by_class() {
    use trino_core::lit::LinearBlend;
    let s = scene("");
    assert_eq!(s.environment.core_linear_blend(), None);
    assert!(!s.to_ron().contains("linear_blend"));
    // Without `linear_light`, one class at a time.
    let s = scene("linear_blend: Some((text: true)),");
    let text = LinearBlend {
        text: true,
        ..LinearBlend::OFF
    };
    assert_eq!(s.environment.core_linear_blend(), Some(text));
    assert_eq!(s.environment.core_linear_light(), None);
    let again = Scene::from_ron(&s.to_ron()).expect("its own text parses");
    assert_eq!(again.environment.linear_blend, s.environment.linear_blend);
    // All off is off.
    let off = scene("linear_blend: Some(()),").environment;
    assert_eq!(off.core_linear_blend(), None);
    // A misspelt class is an error, not a silent encoded blend.
    let bad = SCENE.replace("BLOCK", "linear_blend: Some((txt: true)),");
    assert!(Scene::from_ron(&bad).is_err());
}

#[test]
fn the_exported_code_carries_the_blend() {
    let lib = trino_scene::Library::default();
    let export = |s: &Scene| trino_scene::codegen::to_rust_for(s, &lib, Target::Pc).0;
    let none = export(&scene(""));
    assert!(none.contains("pub const LINEAR_BLEND: Option<LinearBlend> = None;"));
    let code = export(&scene("linear_blend: Some((scene: true, text: true)),"));
    assert!(
        code.contains("scene: true,\n    ui: false,\n    text: true,"),
        "{code}"
    );
}

/// What the surfaces mirror (ADR 0069): off and unwritten unless asked for,
/// the ambient's colors or its own.
#[test]
fn a_reflection_is_asked_for_and_survives_a_save() {
    let s = scene("linear_light: Some((sun: 2.0)),");
    assert_eq!(
        s.environment.core_linear_light().unwrap().reflection,
        Reflection::OFF
    );
    let text = s.to_ron();
    assert!(!text.contains("reflection") && !text.contains("surroundings"));

    let s = scene(
        "linear_light: Some((reflection: 0.5, ambient: Trilight(sky: (255, 0, 0), \
         equator: (0, 255, 0), ground: (0, 0, 255), intensity: 0.5))),",
    );
    let ambient = Reflection {
        sky: Vec3::new(0.5, 0.0, 0.0),
        horizon: Vec3::new(0.0, 0.5, 0.0),
        ground: Vec3::new(0.0, 0.0, 0.5),
        strength: 0.5,
        grazing: 0.0,
    };
    assert_eq!(
        s.environment.core_linear_light().unwrap().reflection,
        ambient
    );
    // The export writes every number, the strength too.
    let lib = trino_scene::Library::default();
    let export = |s: &Scene| trino_scene::codegen::to_rust_for(s, &lib, Target::Pc).0;
    let code = export(&s);
    let want = "reflection: trino_core::lit::Reflection {
        sky: Vec3::new(0.5, 0.0, 0.0),
        horizon: Vec3::new(0.0, 0.5, 0.0),
        ground: Vec3::new(0.0, 0.0, 0.5),
        strength: 0.5,
        grazing: 0.0,
    },";
    assert!(code.contains(want), "{code}");

    let s = scene(
        "linear_light: Some((reflection: 1.0, surroundings: Gradient(sky: (0, 0, 255), \
         horizon: (255, 255, 255), ground: (255, 0, 0), intensity: 3.0))),",
    );
    let own = Reflection {
        sky: Vec3::new(0.0, 0.0, 3.0),
        horizon: Vec3::ONE * 3.0,
        ground: Vec3::new(3.0, 0.0, 0.0),
        strength: 1.0,
        grazing: 0.0,
    };
    assert_eq!(s.environment.core_linear_light().unwrap().reflection, own);
    let again = Scene::from_ron(&s.to_ron()).expect("its own text parses");
    assert_eq!(again.environment.linear_light, s.environment.linear_light);

    let code = export(&s);
    assert!(code.contains("horizon: Vec3::new(3.0, 3.0, 3.0)"), "{code}");

    // A file's bad numbers mirror nothing.
    for reflection in [-1.0, f32::NAN, f32::INFINITY] {
        let l = LinearLightDef {
            reflection,
            surroundings: LinearSurroundingsDef::Ambient,
            ..Default::default()
        };
        assert_eq!(
            l.core(&trino_core::DEFAULT_LIGHT).reflection,
            Reflection::OFF
        );
    }
}

/// The measured rim and the metals' own highlights (ADR 0083): unwritten
/// unless asked for, held to 0..1, exported.
#[test]
fn the_measured_terms_are_asked_for_and_survive_a_save() {
    let plain = scene("linear_light: Some((reflection: 1.0)),");
    let text = plain.to_ron();
    assert!(!text.contains("grazing") && !text.contains("metal_shine"));

    let s = scene("linear_light: Some((reflection: 1.0, grazing: 0.75, metal_shine: 0.5)),");
    let l = s.environment.core_linear_light().unwrap();
    assert_eq!((l.reflection.grazing, l.metal_shine), (0.75, 0.5));
    let again = Scene::from_ron(&s.to_ron()).expect("its own text parses");
    assert_eq!(again.environment.linear_light, s.environment.linear_light);
    let lib = trino_scene::Library::default();
    let code = trino_scene::codegen::to_rust_for(&s, &lib, Target::Pc).0;
    assert!(
        code.contains("grazing: 0.75,") && code.contains("metal_shine: 0.5,"),
        "{code}"
    );

    // The highlights don't need a reflection.
    let s = scene("linear_light: Some((metal_shine: 9.0, grazing: 1.0)),");
    let l = s.environment.core_linear_light().unwrap();
    assert_eq!((l.metal_shine, l.reflection), (1.0, Reflection::OFF));
}

/// How a spot's cone fades: unwritten while it is the falloff's own,
/// read, saved and exported.
#[test]
fn the_cone_is_asked_for_and_survives_a_save() {
    use trino_core::lit::ConeFade;
    let plain = scene("linear_light: Some((falloff: InverseSquare)),");
    assert!(!plain.to_ron().contains("cone"));
    let got = |s: &Scene| s.environment.core_linear_light().unwrap().cone;
    assert_eq!(got(&plain), ConeFade::Falloff);
    let lib = trino_scene::Library::default();
    let export = |s: &Scene| trino_scene::codegen::to_rust_for(s, &lib, Target::Pc).0;
    assert!(!export(&plain).contains("ConeFade"));
    for (name, want) in [("Smooth", ConeFade::Smooth), ("Squared", ConeFade::Squared)] {
        let s = scene(&format!("linear_light: Some((cone: {name})),"));
        assert_eq!(got(&s), want);
        let again = Scene::from_ron(&s.to_ron()).expect("its own text parses");
        assert_eq!(got(&again), want);
        let code = export(&s);
        assert!(
            code.contains(&format!("cone: trino_core::lit::ConeFade::{name},")),
            "{code}"
        );
    }
}
