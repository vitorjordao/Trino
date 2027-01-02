//! The brush on a lawn (issue #374): a stroke bares the ground and names the
//! file on the lawn, one undo takes both back, and a click takes one plant
//! out. With the helpers of [`crate::ui_tests`], `#[ignore]`d the same way.

use std::path::Path;

use eframe::egui::{Key, Modifiers};
use trino_asset_pipeline::plant_paint::PlantPaint;
use trino_core::Vec3;
use trino_scene::Entity;
use trino_scene::art::{FoliageArea, FoliageDef};

use crate::app::Cmd;
use crate::tools::plant_brush::PlantTool;
use crate::ui_tests::{click, evidence, find, leave_temp_project, set_value, wait_up_to};
use crate::ui_tests_tools::{WIDE, crate_at, drag, editor, proj, select};

const FILE: &str = "paint/showcase/Lawn.plants.ron";
/// The top of the ground.
const TOP: f32 = 0.1;

fn yard() -> Vec<Entity> {
    let mut ground = crate_at("Ground", [0.0, 0.0, 0.0]);
    ground.transform.scale = [8.0, TOP, 8.0];
    let mut lawn = Entity::new("Lawn").at([0.0, 0.5, 0.0]);
    lawn.foliage = Some(FoliageDef {
        rules: "foliage/lawn".into(),
        area: FoliageArea::Box([6.0, 2.0, 6.0]),
        density: 1.0,
        seed: None,
        paint: None,
    });
    vec![ground, lawn]
}

fn painted(tmp: &Path) -> Option<PlantPaint> {
    let text = std::fs::read_to_string(tmp.join(FILE)).ok()?;
    Some(PlantPaint::parse(&text).expect("a plant paint file"))
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_brush_stroke_on_a_lawn_is_one_step_and_bares_the_ground() {
    let Some((mut h, tmp, repo)) = editor(yard(), WIDE) else {
        return;
    };
    select(&mut h, &["Lawn"]);
    h.key_press(Key::B);
    h.run_steps(3);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (1.0, 0.0);
    }
    wait_up_to(&mut h, 120, "the lawn's plants", |app| {
        !app.scene_view.brush.lawn.near(0.0, 0.0, 0.6).is_empty()
    });
    let scene_before = h.state().doc.scene.clone();
    let p = proj(&h);
    let ground = |x: f32| p.project(Vec3::new(x, TOP, 0.0)).expect("on screen");
    drag(&mut h, &[ground(-0.8), ground(0.0), ground(0.8)]);
    wait_up_to(&mut h, 60, "the file", |_| painted(tmp.path()).is_some());
    let paint = painted(tmp.path()).unwrap();
    assert!(paint.share(0.0, 0.0) < 0.01, "bare under the stroke");
    assert!(paint.share(0.0, 2.5) > 0.99, "and only there");
    let named = |h: &egui_kittest::Harness<'static, crate::app::App>| {
        let scene = &h.state().doc.scene;
        let lawn = scene.get(&find(scene, "Lawn")).unwrap();
        lawn.foliage.as_ref().unwrap().paint.clone()
    };
    assert_eq!(named(&h).as_deref(), Some("paint/showcase/Lawn"));
    // The products grow nothing there, and the view has them.
    wait_up_to(&mut h, 120, "the bare patch", |app| {
        let lawn = &app.scene_view.brush.lawn;
        lawn.ready() && lawn.near(0.0, 0.0, 0.6).is_empty()
    });
    assert!(
        !h.state()
            .scene_view
            .brush
            .lawn
            .near(0.0, 2.0, 0.8)
            .is_empty()
    );
    evidence(&mut h, "plant_stroke.png");

    // One undo takes back the line and the file, and there is no more.
    let after = h.state().doc.scene.clone();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(5);
    assert!(h.state().doc.scene == scene_before, "the line went back");
    assert!(painted(tmp.path()).is_none(), "and the file");
    assert!(!h.state().doc.can_undo(), "one step");
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(5);
    assert!(h.state().doc.scene == after, "redone");
    assert_eq!(painted(tmp.path()).unwrap(), paint);

    // A click takes one plant out, in a step of its own.
    h.state_mut().scene_view.brush.settings.plants.tool = PlantTool::Take;
    wait_up_to(&mut h, 120, "the lawn read again", |app| {
        let lawn = &app.scene_view.brush.lawn;
        lawn.ready() && !lawn.near(0.0, 2.0, 0.8).is_empty()
    });
    let plant = h.state().scene_view.brush.lawn.near(0.0, 2.0, 0.8)[0];
    let standing = h.state().scene_view.brush.lawn.near(0.0, 0.0, 10.0).len();
    let p = proj(&h);
    let at = p.project(plant).expect("on screen");
    // (The ray from the eye meets the ground behind the plant's foot.)
    let foot = p.project(Vec3::new(plant.x, TOP, plant.z)).unwrap_or(at);
    drag(&mut h, &[foot, foot]);
    wait_up_to(&mut h, 60, "a hole", |_| {
        painted(tmp.path()).is_some_and(|p| !p.out.is_empty())
    });
    assert_eq!(painted(tmp.path()).unwrap().out.len(), 1);
    wait_up_to(&mut h, 120, "one plant fewer", |app| {
        let lawn = &app.scene_view.brush.lawn;
        lawn.ready() && lawn.near(0.0, 0.0, 10.0).len() + 1 == standing
    });
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(5);
    assert!(painted(tmp.path()).unwrap().out.is_empty(), "undone alone");
    leave_temp_project(&repo);
}

/// The scene's wind from the Inspector (issue #374): on, tuned, saved to the
/// file, and one undo away from none.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_wind_is_set_in_the_scene_settings_and_saved() {
    let Some((mut h, tmp, repo)) = editor(yard(), WIDE) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    click(&mut h, "Wind (PC and Web)");
    h.run_steps(3);
    let wind =
        |h: &egui_kittest::Harness<'static, crate::app::App>| h.state().doc.scene.environment.wind;
    assert_eq!(wind(&h), Some(trino_scene::WindDef::default()));
    set_value(&mut h, "Wind strength", 1.5);
    assert_eq!(wind(&h).unwrap().strength, 1.5);
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(3);
    let text = std::fs::read_to_string(tmp.path().join("scenes/showcase.scene.ron")).unwrap();
    assert!(text.contains("strength: 1.5"), "{text}");
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert_eq!(wind(&h), None, "undo");
    leave_temp_project(&repo);
}
