//! The brush on a lawn (issue #374): a stroke bares the ground and names the
//! file on the lawn, one undo takes both back, and a click takes one plant
//! out. With the helpers of [`crate::ui_tests`], `#[ignore]`d the same way.

use std::path::Path;

use eframe::egui::{Key, Modifiers};
use trino_asset_pipeline::plant_paint::PlantPaint;
use trino_core::{HwTier, QualityPreset, Vec3};
use trino_platform_pc::SimProfile;
use trino_scene::art::{FoliageArea, FoliageDef};
use trino_scene::{Entity, Scene};

use crate::app::Cmd;
use crate::tools::plant_brush::PlantTool;
use crate::ui_tests::{
    click, evidence, find, leave_temp_project, set_value, temp_project_app_with, wait_up_to,
};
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
    // A hand that moves while it is down is still one click.
    let moved = |dx: f32| foot + eframe::egui::vec2(dx, 0.0);
    drag(&mut h, &[foot, moved(4.0), moved(9.0), moved(14.0)]);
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

/// The next stroke pressed while the lawn is read again keeps all of itself:
/// right after the first one named the file, and over a read that arrives
/// while the button is down.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_stroke_begun_while_the_lawn_is_read_again_is_kept() {
    let Some((mut h, tmp, repo)) = editor(yard(), WIDE) else {
        return;
    };
    lawn_brush(&mut h, "Lawn");
    let p = proj(&h);
    let ground = |x: f32, z: f32| p.project(Vec3::new(x, TOP, z)).expect("on screen");
    let bare = |x: f32, z: f32| painted(tmp.path()).is_some_and(|p| p.share(x, z) < 0.05);
    // Press, move half way, let the held read in, move on, release; `hold_next`
    // holds the read the release sets off.
    let stroke = |h: &mut Harness, z: f32, hold_next: bool| {
        let [a, b, c] = [-1.2, 0.0, 1.2].map(|x| ground(x, z));
        h.hover_at(a);
        h.run_steps(2);
        h.drag_at(a);
        h.run_steps(1);
        h.hover_at(b);
        h.run_steps(2);
        h.state_mut().scene_view.brush.lawn.hold = false;
        h.run_steps(4);
        h.hover_at(c);
        h.run_steps(2);
        h.state_mut().scene_view.brush.lawn.hold = hold_next;
        h.drop_at(c);
        h.run_steps(3);
    };

    // The first stroke names the file; the scene's new revision is not read.
    drag(&mut h, &[ground(-1.2, -1.5), ground(1.2, -1.5)]);
    wait_up_to(&mut h, 60, "the file", |_| bare(0.0, -1.5));
    h.state_mut().scene_view.brush.lawn.hold = true;
    stroke(&mut h, 0.0, true);
    wait_up_to(&mut h, 60, "the second stroke", |_| bare(1.2, 0.0));
    assert!(
        bare(-1.2, 0.0) && bare(0.0, -1.5),
        "the start of it, and the first"
    );

    // The bake of the second stroke reads the lawn again: that one is held.
    wait_up_to(&mut h, 120, "a read on its way", |app| {
        app.scene_view.brush.lawn.reading()
    });
    stroke(&mut h, 1.5, false);
    wait_up_to(&mut h, 60, "the third stroke", |_| bare(1.2, 1.5));
    assert!(bare(-1.2, 1.5), "the start of the third");
    assert!(bare(0.0, 0.0) && bare(0.0, -1.5), "and the two before");
    leave_temp_project(&repo);
}

/// A stroke no file could take is kept: the next one paints over it, and Save
/// writes both and names the file.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_lawns_unwritten_stroke_is_painted_over_and_saved() {
    let Some((mut h, tmp, repo)) = editor(yard(), WIDE) else {
        return;
    };
    lawn_brush(&mut h, "Lawn");
    let p = proj(&h);
    let ground = |x: f32, z: f32| p.project(Vec3::new(x, TOP, z)).expect("on screen");
    let block = tmp.path().join("paint");
    std::fs::write(&block, "in the way").unwrap();
    let kept_bare = |app: &crate::app::App, x: f32, z: f32| {
        app.doc.unwritten.first().is_some_and(|f| {
            let text = String::from_utf8_lossy(&f.now);
            PlantPaint::parse(&text).is_ok_and(|p| p.share(x, z) < 0.05)
        })
    };
    drag(&mut h, &[ground(-1.2, -1.5), ground(1.2, -1.5)]);
    wait_up_to(&mut h, 60, "the kept stroke", |app| {
        kept_bare(app, 0.0, -1.5)
    });
    h.run_steps(5);
    drag(&mut h, &[ground(-1.2, 0.0), ground(1.2, 0.0)]);
    wait_up_to(&mut h, 60, "the next one", |app| kept_bare(app, 0.0, 0.0));
    assert!(kept_bare(h.state(), 0.0, -1.5), "over the first");
    std::fs::remove_file(&block).unwrap();
    h.state_mut().cmds.push(Cmd::Save);
    wait_up_to(&mut h, 60, "the file", |_| painted(tmp.path()).is_some());
    let paint = painted(tmp.path()).unwrap();
    assert!(paint.share(0.0, -1.5) < 0.05 && paint.share(0.0, 0.0) < 0.05);
    assert!(h.state().doc.unwritten.is_empty());
    let scene = &h.state().doc.scene;
    let lawn = scene.get(&find(scene, "Lawn")).unwrap();
    let named = lawn.foliage.as_ref().unwrap().paint.as_deref();
    assert_eq!(named, Some("paint/showcase/Lawn"));
    leave_temp_project(&repo);
}

/// A duplicated lawn paints a file of its own, from what the shared one holds,
/// and a lawn's brush knows its own plants alone.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_duplicated_lawn_paints_a_file_of_its_own() {
    // Two lawns side by side, both naming one file.
    let mut entities = yard();
    let mut lawn = entities.pop().unwrap();
    {
        let f = lawn.foliage.as_mut().unwrap();
        f.area = FoliageArea::Box([3.0, 2.0, 3.0]);
        f.paint = Some("paint/showcase/Lawn".into());
    }
    let mut copy = lawn.clone();
    lawn.transform.pos = [-1.5, 0.5, 0.0];
    copy.transform.pos = [1.5, 0.5, 0.0];
    copy.name = "Copy".into();
    entities.extend([lawn, copy]);
    let mut scene = Scene::new("tools");
    scene.entities = entities;
    let text = scene.to_ron();
    let shared = "(version: 1, out: [(at: (9.0, 0.0, 9.0), r: 0.1)])";
    // (The shared file is there when the editor opens the scene.)
    let Some((mut h, tmp, repo)) = temp_project_app_with(WIDE, move |_, project| {
        std::fs::write(project.join("scenes/showcase.scene.ron"), text).unwrap();
        std::fs::create_dir_all(project.join("paint/showcase")).unwrap();
        std::fs::write(project.join(FILE), shared).unwrap();
    }) else {
        return;
    };
    h.state_mut().scene_view.cam = crate::gizmo::OrbitCam::default();
    h.run_steps(6);

    lawn_brush(&mut h, "Copy");
    let lawn = &h.state().scene_view.brush.lawn;
    assert!(!lawn.near(1.5, 0.0, 1.0).is_empty(), "its own plants");
    assert!(lawn.near(-1.5, 0.0, 1.0).is_empty(), "not the other's");
    let p = proj(&h);
    let ground = |x: f32| p.project(Vec3::new(x, TOP, 0.0)).expect("on screen");
    drag(&mut h, &[ground(1.0), ground(2.0)]);
    let own = tmp.path().join("paint/showcase/Copy.plants.ron");
    wait_up_to(&mut h, 60, "its own file", |_| own.exists());
    let own = PlantPaint::parse(&std::fs::read_to_string(own).unwrap()).unwrap();
    assert!(own.share(0.0, 0.0) < 0.05, "painted at its own middle");
    assert_eq!(own.out.len(), 1, "with what the shared file held");
    let original = std::fs::read_to_string(tmp.path().join(FILE)).unwrap();
    assert_eq!(original, shared, "the original's file");
    let scene = &h.state().doc.scene;
    let paint = |name: &str| {
        let lawn = scene.get(&find(scene, name)).unwrap();
        lawn.foliage.as_ref().unwrap().paint.clone()
    };
    assert_eq!(paint("Copy").as_deref(), Some("paint/showcase/Copy"));
    assert_eq!(paint("Lawn").as_deref(), Some("paint/showcase/Lawn"));
    leave_temp_project(&repo);
}

type Harness = egui_kittest::Harness<'static, crate::app::App>;

/// The brush on the lawn `name`, once its plants are read.
fn lawn_brush(h: &mut Harness, name: &str) {
    select(h, &[name]);
    h.key_press(Key::B);
    h.run_steps(3);
    let s = &mut h.state_mut().scene_view.brush.settings;
    (s.radius, s.falloff) = (0.5, 0.0);
    wait_up_to(h, 120, "the lawn's plants", |app| {
        let lawn = &app.scene_view.brush.lawn;
        lawn.ready() && !lawn.near(0.0, 0.0, 10.0).is_empty()
    });
}

/// Play here draws the plants as the Game view's preset has them, in the
/// scene's wind.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_here_has_the_plants_in_the_wind() {
    let Some((mut h, _tmp, repo)) = editor(yard(), WIDE) else {
        return;
    };
    let environment = h.state_mut().doc.scene.environment_mut();
    environment.wind = Some(Default::default());
    (environment.camera.eye, environment.camera.target) = ([0.0, 3.0, -6.0], [0.0, 0.0, 0.0]);
    let app = h.state_mut();
    app.game_view
        .set_profile_tier(SimProfile::Native, HwTier::Base, &app.project);
    // The plants a paused Play here draws on a preset.
    let mut play = |quality: QualityPreset| {
        h.state_mut().game_view.quality = quality;
        h.state_mut().cmds.push(Cmd::PlayHere);
        h.run_steps(3);
        h.state_mut().cmds.push(Cmd::PausePlay);
        h.run_steps(3);
        let session = h.state().game_view.play.as_ref().expect("playing");
        let drawn = session.plants_drawn;
        let blown = h.state().game_view.pixels();
        h.run_steps(2);
        assert!(h.state().game_view.pixels() == blown, "a still picture");
        h.state_mut().game_view.play.as_mut().unwrap().wind = None;
        h.run_steps(2);
        assert!(
            h.state().game_view.pixels() != blown,
            "the wind moved nothing"
        );
        h.state_mut().cmds.push(Cmd::StopPlayHere);
        h.run_steps(3);
        drawn
    };
    let high = play(QualityPreset::High);
    let low = play(QualityPreset::Low);
    assert!(high > 100 && low > 0 && low < high, "{low} and {high}");
    leave_temp_project(&repo);
}
