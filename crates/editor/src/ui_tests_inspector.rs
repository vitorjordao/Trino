//! Headless flows of the Inspector, the material editor and the scene
//! settings, with the helpers of [`crate::ui_tests`]: `#[ignore]`d the same
//! way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests -- --ignored --test-threads=1
//! ```

use eframe::egui;
use egui_kittest::kittest::Queryable;

use crate::ui_tests::{
    click, find, leave_temp_project, pick, set_value, temp_project_app, temp_project_app_with,
};

/// The environment an agent might write for Solid Eleven's 1/64 scale: values
/// the engine accepts and the inspector's ranges do not.
fn hand_written_environment(env: &mut trino_scene::Environment) {
    use trino_scene::{AmbientOcclusionDef, BloomDef, FogDef, PostDef, ShadowsDef, StereoDef};
    env.camera.fov = 15.0;
    env.light.dir = [0.2, 0.9, 0.1]; // from below
    env.light.ambient = 1.5;
    env.fog = Some(FogDef {
        color: [1, 2, 3],
        near: 0.5,
        far: 0.75,
    });
    env.ao = Some(AmbientOcclusionDef {
        radius: 0.02,
        bias: 0.00042,
        intensity: 2.5,
        ..AmbientOcclusionDef::default()
    });
    env.linear_light = Some(trino_scene::LinearLightDef {
        sun: Some(12.0),
        diffuse: 1.5,
        ambient: trino_scene::LinearAmbientDef::Trilight {
            sky: [1, 2, 3],
            equator: [4, 5, 6],
            ground: [7, 8, 9],
            intensity: 9.0,
        },
        reflection: 5.0,
        surroundings: trino_scene::LinearSurroundingsDef::Gradient {
            sky: [9, 8, 7],
            horizon: [6, 5, 4],
            ground: [3, 2, 1],
            intensity: 8.0,
        },
        ..trino_scene::LinearLightDef::default()
    });
    env.shadows = Some(ShadowsDef {
        distance: 0.5,
        soft_growth: 7.0,
        ..ShadowsDef::default()
    });
    env.stereo = Some(StereoDef {
        convergence: 0.01,
        ..StereoDef::default()
    });
    env.post = Some(PostDef {
        exposure: 0.005,
        bloom: Some(BloomDef {
            threshold: 5.0,
            ..BloomDef::default()
        }),
        vignette: 1.5,
        ..PostDef::default()
    });
}

/// Opening a hand-written scene and a hand-written water material, and
/// looking at their inspectors, edits nothing: the document is not dirty, the
/// scene and the material in memory equal what the files say, and no file is
/// rewritten. (egui's sliders used to write their clamped value back every
/// frame they were shown.)
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn showing_hand_written_settings_edits_nothing() {
    use crate::app::{AssetSel, Cmd};
    let mut written = None;
    let Some((mut h, tmp, repo)) =
        temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, project| {
            let scene_path = project.join("scenes/showcase.scene.ron");
            let mut scene =
                trino_scene::Scene::from_ron(&std::fs::read_to_string(&scene_path).unwrap())
                    .unwrap();
            hand_written_environment(&mut scene.environment);
            std::fs::write(&scene_path, scene.to_ron()).unwrap();
            written = Some(scene.environment.clone());
            let mat = project.join("assets/materials/water.material.ron");
            let text = std::fs::read_to_string(&mat).unwrap();
            let text = text
                .replace("wave_amplitude: 0.04", "wave_amplitude: 0.03517")
                .replace("wave_frequency: 0.55", "wave_frequency: 0.01")
                .replace("scale_log2: 1,", "scale_log2: 7,");
            std::fs::write(&mat, text).unwrap();
        })
    else {
        return;
    };
    let written = written.unwrap();
    let scene_file = std::fs::read_to_string("scenes/showcase.scene.ron").unwrap();
    let mat_file = std::fs::read_to_string("assets/materials/water.material.ron").unwrap();
    let water_before = h.state().lib.materials["materials/water"].water;
    assert_eq!(water_before.unwrap().wave_amplitude, 0.03517);

    // Scene settings (nothing selected): every card draws, over many frames.
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(8);
    assert!(
        h.query_by_label("Camera FOV").is_some(),
        "the settings show"
    );
    assert_eq!(h.state().doc.scene.environment, written);
    assert!(!h.state().doc.dirty(), "looking is not an edit");

    // The material's page, then the river piece's inline editor.
    h.state_mut().cmds.push(Cmd::SelectAsset(AssetSel::Material(
        "materials/water".into(),
    )));
    h.run_steps(8);
    assert_eq!(
        h.state().lib.materials["materials/water"].water,
        water_before
    );
    h.state_mut()
        .cmds
        .push(Cmd::SelectAsset(AssetSel::Model("models/river_0_8".into())));
    h.run_steps(3);
    h.state_mut().asset_sel = None;
    let path = find(&h.state().doc.scene, "piece-0-8");
    h.state_mut().cmds.push(Cmd::Select(Some(path)));
    h.run_steps(4);
    click(&mut h, "Edit materials/water");
    h.run_steps(6);
    assert_eq!(
        h.state().lib.materials["materials/water"].water,
        water_before
    );
    assert!(!h.state().doc.dirty());

    // Nothing was written back.
    h.run_steps(10);
    assert_eq!(
        std::fs::read_to_string("scenes/showcase.scene.ron").unwrap(),
        scene_file
    );
    assert_eq!(
        std::fs::read_to_string("assets/materials/water.material.ron").unwrap(),
        mat_file
    );
    drop(tmp);
    leave_temp_project(&repo);
}

/// A prefab document has no environment: the Inspector with nothing
/// selected says so instead of offering cards whose edits `Doc::to_text`
/// would throw away.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_document_has_no_environment_cards() {
    use crate::app::Cmd;
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    assert!(h.query_by_label("Camera FOV").is_some(), "a scene has them");
    h.state_mut()
        .cmds
        .push(Cmd::EditPrefab("prefabs/lamp".into()));
    h.run_steps(4);
    assert!(h.state().doc.is_prefab());
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(4);
    assert!(h.state().doc.sel.active().is_none());
    assert!(
        h.query_by_label_contains("A prefab has no environment")
            .is_some()
    );
    assert!(h.query_by_label("Camera FOV").is_none());
    assert!(h.query_by_label("Light azimuth").is_none());
    assert!(h.query_by_label("Fog start").is_none());
    leave_temp_project(&repo);
}

/// A variant's file is what it changes: nothing the editor does puts a whole
/// prefab in its place, nor one in the place of a whole prefab.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_variants_file_stays_one() {
    use crate::app::Cmd;
    use crate::doc::DocKind;
    const RED: &str = "prefabs/red-lamp.prefab.ron";
    const LAMP: &str = "prefabs/lamp.prefab.ron";
    const TEXT: &str = "// The red one.\n(\n    version: 14,\n    base: (\n        path: \
         \"prefabs/lamp\",\n        overrides: [\n            // hidden\n            (target: \
         \"bulb\", visible: Some(false)),\n        ],\n    ),\n)\n";
    let size = egui::vec2(1600.0, 1000.0);
    let made = temp_project_app_with(size, |_, project| {
        std::fs::write(project.join(RED), TEXT).unwrap();
    });
    let Some((mut h, tmp, repo)) = made else {
        return;
    };
    fn run(h: &mut egui_kittest::Harness<crate::app::App>, cmd: Cmd) -> Vec<String> {
        let from = h.state().log.entries.len();
        h.state_mut().cmds.push(cmd);
        h.run_steps(4);
        let said = h.state().log.entries.iter().skip(from);
        said.map(|l| l.text.clone()).collect()
    }
    let refused = |said: &[String]| {
        let it = |l: &String| l.contains("is a variant") || l.contains("and a variant here");
        assert!(said.iter().any(it), "{said:?}");
    };
    let read = |file: &str| std::fs::read_to_string(file).unwrap();
    // Its edits kept by an editor that died, as a whole prefab and as what
    // they are.
    let whole = read(LAMP);
    let shown = TEXT.replace("Some(false)", "Some(true)");
    for text in [&whole, &shown] {
        h.state_mut().left = vec![crate::autosave::Left {
            path: RED.into(),
            prefab: Some("prefabs/red-lamp".into()),
            level: None,
            file: "red-lamp.ron".into(),
            text: text.into(),
            at: 0,
            moved_on: true,
            base: 0,
            session: tmp.path().join("session"),
        }];
        h.run_steps(4);
        let from = h.state().log.entries.len();
        click(&mut h, "Recover");
        h.run_steps(4);
        let said = h.state().log.entries.iter().skip(from);
        let said: Vec<_> = said.map(|l| l.text.clone()).collect();
        if *text == whole {
            refused(&said);
            assert!(!h.state().doc.is_prefab());
        }
    }
    assert!(h.state().doc.is_variant() && h.state().doc.dirty());
    assert_eq!(h.state().doc.to_text(), shown, "with its comments");
    run(&mut h, Cmd::Undo);
    run(&mut h, Cmd::ExitPrefab);
    assert_eq!(read(RED), TEXT);

    // One that becomes a variant while it is open: what the editor shows is
    // not what the file is, and it is not written.
    run(&mut h, Cmd::EditPrefab("prefabs/lamp".into()));
    let variant = TEXT.replace("prefabs/lamp", "prefabs/tree");
    std::fs::write(LAMP, &variant).unwrap();
    let is_variant = |s: &[String]| {
        s.iter()
            .any(|l| l.contains("is a variant of `prefabs/tree`"))
    };
    assert!(is_variant(&run(&mut h, Cmd::Revert)));
    h.state_mut().doc.scene.entities[0].visible = false;
    h.run_steps(4);
    // (Or that the file has another program's text, once that is known.)
    let changed = |s: &[String]| {
        s.iter()
            .any(|l| l.contains("has another program's changes"))
    };
    for cmd in [Cmd::ExitPrefab, Cmd::Save, Cmd::Revert] {
        let said = run(&mut h, cmd);
        assert!(is_variant(&said) || changed(&said), "{said:?}");
        assert!(h.state().doc.is_prefab());
    }
    let logical = "prefabs/lamp".to_string();
    let kind = |variant| DocKind::Prefab {
        logical: logical.clone(),
        variant,
    };
    assert!(crate::app::parse_doc(&kind(false), &variant).is_err());
    assert!(crate::app::parse_doc(&kind(true), &variant).is_ok());
    assert!(crate::app::parse_doc(&kind(true), &whole).is_err());
    run(&mut h, Cmd::Undo);
    run(&mut h, Cmd::ExitPrefab);
    assert!(!h.state().doc.is_prefab());
    assert_eq!((read(LAMP), read(RED)), (variant, TEXT.to_string()));

    // The changes of an instance go in a variant's file as its own.
    std::fs::write(LAMP, &whole).unwrap();
    h.run_steps(12);
    let mut lamp = trino_scene::Entity::new("red");
    let mut instance = trino_scene::PrefabInstance::new("prefabs/red-lamp");
    instance.overrides.push(trino_scene::Override {
        target: "post".into(),
        tint: Some([200, 0, 0, 255]),
        ..Default::default()
    });
    lamp.prefab = Some(instance);
    let at = h.state().doc.scene.entities.len();
    h.state_mut().doc.scene.entities.push(lamp);
    h.run_steps(2);
    run(&mut h, Cmd::ApplyOverrides(vec![at]));
    let red = read(RED);
    let file = trino_scene::Prefab::from_ron(&red).unwrap();
    assert_eq!(file.base.map(|b| b.overrides.len()), Some(2), "{red}");
    assert!(red.contains("// hidden") && !red.contains("root:"), "{red}");

    // What has no place in one stays, and what breaks by it is told.
    let parse = |text: &str| trino_scene::Prefab::from_ron(text).unwrap();
    let arm = r#"(name: "arm", children: [(name: "blade")])"#;
    let bell = r#"(name: "bell", props: Some((kind: "k", fields: [
        (key: "to", value: Entity("./foot"))])))"#;
    let post = format!(
        r#"(version: 14, root: (name: "post", children: [{arm}, {arm}, {bell}, (name: "foot")]))"#
    );
    let one_arm = r#"(version: 14, base: (path: "prefabs/twins", overrides: [
        (target: "arm", removed: true)]))"#;
    let lib = &mut h.state_mut().lib;
    lib.insert_prefab("prefabs/twins", parse(&post));
    lib.insert_prefab("prefabs/one-arm", parse(one_arm));
    let hide = |part: &str| trino_scene::Override {
        target: part.into(),
        visible: Some(false),
        ..Default::default()
    };
    let instance = h.state_mut().doc.scene.entities[at].prefab.as_mut();
    *instance.unwrap() = trino_scene::PrefabInstance {
        path: "prefabs/one-arm".into(),
        overrides: vec![hide("arm/blade"), hide("foot")],
    };
    let said = run(&mut h, Cmd::ApplyOverrides(vec![at]));
    for want in [
        "stays on the instance: `arm/blade` can not be changed in `prefabs/one-arm`",
        "wrong from now on, by this change: post/bell: props `to` refers to `post/foot`",
    ] {
        assert!(said.iter().any(|l| l.starts_with(want)), "{said:?}");
    }
    let lamp = h.state_mut().doc.scene.entities[at]
        .prefab
        .as_mut()
        .unwrap();
    assert_eq!(lamp.overrides, [hide("arm/blade")]);
    *lamp = trino_scene::PrefabInstance::new("prefabs/red-lamp");

    // And the file is one before the editor knows (its library says a whole
    // prefab still): it stays, and the instance keeps what it changes.
    let known = trino_scene::Prefab::from_ron(&whole).unwrap();
    let app = h.state_mut();
    app.lib.insert_prefab("prefabs/red-lamp", known.clone());
    let lamp = app.doc.scene.entities[at].prefab.as_mut().unwrap();
    lamp.overrides.push(trino_scene::Override {
        target: "post".into(),
        tint: Some([0, 200, 0, 255]),
        ..Default::default()
    });
    let instance = lamp.clone();
    refused(&run(&mut h, Cmd::ApplyOverrides(vec![at])));
    assert_eq!(read(RED), red);
    let lamp = &h.state().doc.scene.entities[at];
    assert_eq!(lamp.prefab.as_ref(), Some(&instance));
    assert_eq!(h.state().lib.prefabs["prefabs/red-lamp"], known);
    drop(h);
    leave_temp_project(&repo);
}

/// The fog's Start and Full edits keep `near >= 0` and `far > near`
/// (the engine divides by `far - near`).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn fog_start_and_full_edits_stay_ordered() {
    use crate::app::Cmd;
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    let fog = h
        .state()
        .doc
        .scene
        .environment
        .fog
        .expect("the showcase has fog");
    assert_eq!((fog.near, fog.far), (16.0, 42.0));
    set_value(&mut h, "Fog start", 90.0);
    let fog = h.state().doc.scene.environment.fog.unwrap();
    assert!(fog.near < fog.far && fog.near >= 0.0, "{fog:?}");
    set_value(&mut h, "Fog start", -4.0);
    assert_eq!(h.state().doc.scene.environment.fog.unwrap().near, 0.0);
    set_value(&mut h, "Fog full", -3.0);
    let fog = h.state().doc.scene.environment.fog.unwrap();
    assert!(fog.far > fog.near, "{fog:?}");
    leave_temp_project(&repo);
}

/// Inspector rows that were rewriting what they were given: picking the
/// mesh already in use keeps its clip, a material the library doesn't have
/// is flagged.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn re_picking_a_mesh_keeps_its_clip_and_a_missing_material_is_flagged() {
    use crate::app::Cmd;
    use trino_scene::AnimComponent;
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let path = find(&h.state().doc.scene, "loose-crate");
    let mesh = h
        .state()
        .doc
        .scene
        .get(&path)
        .unwrap()
        .model
        .as_ref()
        .expect("the crate has a model")
        .path
        .clone();
    {
        let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
        let m = e.model.as_mut().unwrap();
        m.anim = Some(AnimComponent {
            clip: "walk".into(),
            speed: 1.5,
        });
        m.material = Some("materials/typo".into());
    }
    h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("not found: materials/typo")
            .is_some(),
        "the missing material is flagged"
    );
    pick(&mut h, "Model mesh", &mesh);
    let m = h
        .state()
        .doc
        .scene
        .get(&path)
        .unwrap()
        .model
        .clone()
        .unwrap();
    assert_eq!(m.path, mesh);
    assert_eq!(
        m.anim.as_ref().map(|a| (a.clip.as_str(), a.speed)),
        Some(("walk", 1.5)),
        "the same mesh, the same clip"
    );
    // A material the library has: no flag.
    let real = h.state().lib.materials.keys().next().cloned().unwrap();
    h.state_mut()
        .doc
        .scene
        .get_mut(&path)
        .unwrap()
        .model
        .as_mut()
        .unwrap()
        .material = Some(real);
    h.run_steps(3);
    assert!(h.query_by_label_contains("not found:").is_none());
    leave_temp_project(&repo);
}

/// The Material row's "+": a material made for the entity is written,
/// set on its model, and the entity stays selected (from the Assets panel
/// the new material is what shows instead).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_material_made_from_the_inspector_goes_on_the_entity() {
    use crate::app::Cmd;
    use crate::dialogs::Dialog;
    let Some((mut h, tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let path = find(&h.state().doc.scene, "loose-crate");
    h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
    h.state_mut()
        .cmds
        .push(Cmd::Open(Dialog::new_material_for(path.clone())));
    h.run_steps(3);
    h.get_by_label_contains("The selected entity's model takes the new material");
    match &mut h.state_mut().dialog {
        Some(Dialog::NewMaterial { name, def, .. }) => {
            *name = "crate-skin".into();
            def.tint = [200, 40, 40, 255];
        }
        _ => panic!("the new material dialog is open"),
    }
    h.run_steps(2);
    click(&mut h, "Create");
    h.run_steps(3);
    let app = h.state();
    assert!(app.dialog.is_none());
    let model = app.doc.scene.get(&path).unwrap().model.clone().unwrap();
    assert_eq!(model.material.as_deref(), Some("materials/crate-skin"));
    assert_eq!(app.doc.sel.active(), Some(&path), "still selected");
    assert!(app.asset_sel.is_none(), "the entity shows, not the asset");
    let file = tmp.path().join("assets/materials/crate-skin.material.ron");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("200"),
        "the dialog's tint is in the file: {text}"
    );
    assert!(app.doc.dirty(), "the scene has an edit to save");
    // An entity without a model: the material is made and shown as an asset.
    let empty = find(&h.state().doc.scene, "ground");
    assert!(h.state().doc.scene.get(&empty).unwrap().model.is_none());
    h.state_mut().cmds.push(Cmd::NewMaterial(
        "no-model".into(),
        trino_scene::MaterialDef::default(),
        Some(empty),
    ));
    h.run_steps(3);
    assert_eq!(
        h.state().asset_sel,
        Some(crate::app::AssetSel::Material("materials/no-model".into()))
    );
    leave_temp_project(&repo);
}

/// The new Inspector rows (shadows' soft growth and fade height, the missing
/// material warning, the Light card) fit the window with every card open, at
/// the minimum and a big size. (The whole-editor audit stops at an unrelated
/// Scene view overlap at 960x600, `View orientation`, so this flow checks the
/// rest itself and skips that one line.)
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn inspector_rows_fit_the_window_with_every_card_open() {
    use crate::app::Cmd;
    use crate::layout_audit::{problems, settle, widgets};
    for size in [egui::vec2(960.0, 600.0), egui::vec2(1600.0, 940.0)] {
        let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
            return;
        };
        {
            let env = &mut h.state_mut().doc.scene.environment;
            env.ao = Some(trino_scene::AmbientOcclusionDef::default());
            env.linear_light = Some(trino_scene::LinearLightDef {
                sun: Some(1.0),
                ambient: trino_scene::LinearAmbientDef::Trilight {
                    sky: [200, 210, 255],
                    equator: [120, 120, 120],
                    ground: [60, 45, 30],
                    intensity: 1.0,
                },
                reflection: 1.0,
                surroundings: trino_scene::LinearSurroundingsDef::Gradient {
                    sky: [200, 210, 255],
                    horizon: [240, 240, 240],
                    ground: [60, 45, 30],
                    intensity: 1.0,
                },
                ..trino_scene::LinearLightDef::default()
            });
            env.shadows = Some(trino_scene::ShadowsDef::default());
            env.stereo = Some(trino_scene::StereoDef::default());
            env.post = Some(trino_scene::PostDef::default());
        }
        let check = |h: &mut egui_kittest::Harness<'static, crate::app::App>, what: &str| {
            settle(h);
            let w = widgets(h, Some(&h.ctx));
            let p: Vec<String> = problems(&w, size, true)
                .into_iter()
                .filter(|l| !l.contains("View orientation"))
                .collect();
            assert!(p.is_empty(), "{what} at {size:?}:\n{}", p.join("\n"));
        };
        h.state_mut().cmds.push(Cmd::Select(None));
        h.run_steps(4);
        check(&mut h, "scene settings");
        let path = find(&h.state().doc.scene, "loose-crate");
        h.state_mut()
            .doc
            .scene
            .get_mut(&path)
            .unwrap()
            .model
            .as_mut()
            .unwrap()
            .material = Some("materials/typo".into());
        h.state_mut().cmds.push(Cmd::Select(Some(path)));
        h.run_steps(4);
        check(&mut h, "an entity with a missing material");
        leave_temp_project(&repo);
    }
}

/// The texel density reading (issue #363): a line per platform the project
/// targets for the selected entity, a prefab instance with its parts
/// included, and nothing in a project without `[art] texel_density`.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_inspector_reads_the_selections_texel_density() {
    use crate::app::Cmd;
    let art = |declared: bool| {
        move |_: &std::path::Path, project: &std::path::Path| {
            std::fs::write(
                project.join("prefabs/stack.prefab.ron"),
                "(version: 13, root: (name: \"stack\", children: [\
                 (name: \"low\", model: Some((path: \"models/crate\"))),\
                 (name: \"high\", transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), \
                 scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/crate\")))]))",
            )
            .unwrap();
            let path = project.join("scenes/showcase.scene.ron");
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text.replacen(
                "entities: [",
                "entities: [(name: \"stacked\", prefab: Some((path: \"prefabs/stack\"))),",
                1,
            );
            std::fs::write(&path, text).unwrap();
            if !declared {
                return;
            }
            let path = project.join("assets/manifest.toml");
            let mut text = std::fs::read_to_string(&path).unwrap();
            // 32² bricks over meter-wide faces: on target for the N64, far
            // under the PC's.
            text.push_str("\n[art]\ntexel_density = { pc = 512, n64 = 32 }\n");
            std::fs::write(&path, text).unwrap();
        }
    };
    for declared in [false, true] {
        let size = egui::vec2(1600.0, 940.0);
        let Some((mut h, _tmp, repo)) = temp_project_app_with(size, art(declared)) else {
            return;
        };
        let pillar = find(&h.state().doc.scene, "pillar-1");
        h.state_mut().cmds.push(Cmd::Select(Some(pillar)));
        h.run_steps(6);
        assert_eq!(
            h.query_all_by_label_contains("Texel density").count(),
            usize::from(declared)
        );
        if declared {
            // The PC, and the Web which follows it; then the N64. The 3DS
            // has no target in this project, so it has no line.
            let lines = |text: &str| h.query_all_by_label_contains(text).count();
            assert_eq!(lines("px/m, target 512: under"), 2);
            assert_eq!(lines("px/m, target"), 3);
        }
        // A prefab instance reads its parts: four surfaces on the PC.
        let stacked = find(&h.state().doc.scene, "stacked");
        h.state_mut().cmds.push(Cmd::Select(Some(stacked)));
        h.run_steps(6);
        assert_eq!(
            h.query_all_by_label_contains("px/m, target").count(),
            if declared { 3 } else { 0 }
        );
        if declared {
            // Both crates are off on the PC and the Web; on the N64 they are
            // on target, so nothing more is counted there.
            assert_eq!(h.query_all_by_label_contains("(+1 more)").count(), 2);
        }
        leave_temp_project(&repo);
    }
}
