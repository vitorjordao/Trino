//! What is kept from one frame to the next (issue #329) is made again when
//! what it was made from changes: a test for each thing it can change by, and
//! the frames in between that make nothing. Small scenes; the work on a large
//! one is counted in [`crate::ui_tests_large`].
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui;
use egui_kittest::Harness;
use trino_platform_pc::SimProfile;
use trino_scene::{
    AnimComponent, ColliderComponent, Entity, MaterialDef, ModelComponent, PlatformVariants, Scene,
    ShapeDef, Target, Variant, VisComponent,
};

use crate::app::{App, Cmd, Tab};
use crate::large_scene::settle;
use crate::ui_tests::{leave_temp_project, temp_project_app_timed};

type Window = (Harness<'static, App>, tempfile::TempDir, std::path::PathBuf);

/// The editor on a scene of these entities, looking at the origin.
fn editor(entities: Vec<Entity>) -> Option<Window> {
    let mut scene = Scene::new("kept");
    scene.entities = entities;
    let size = egui::vec2(1600.0, 1000.0);
    let mut opened = temp_project_app_timed(size, 1.0 / 60.0, |_, to| {
        std::fs::write(to.join("scenes/kept.scene.ron"), scene.to_ron()).unwrap();
    })?;
    let h = &mut opened.0;
    let file = std::path::PathBuf::from("scenes/kept.scene.ron");
    h.state_mut().cmds.push(Cmd::OpenScene(file));
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.name, "kept");
    let from = trino_core::Vec3::new(0.0, 1.5, -9.0);
    let cam = &mut h.state_mut().scene_view.cam;
    cam.look_from(from, trino_core::Vec3::ZERO);
    settle(h);
    Some(opened)
}

fn model(name: &str, path: &str) -> Entity {
    let mut e = Entity::new(name);
    e.model = Some(ModelComponent::new(path));
    e
}

/// How many pictures the Scene view draws in `frames` frames.
fn pictures(h: &mut Harness<'static, App>, frames: usize) -> usize {
    let from = h.state().scene_view.pictures;
    h.run_steps(frames);
    h.state().scene_view.pictures - from
}

/// The Scene view draws a still scene once, and on every frame one where a
/// clip plays, a texture scrolls or a liquid flows, unless they are paused; a
/// material changed in the library shows, once.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn what_moves_is_drawn_on_every_frame_and_what_is_still_once() {
    let Some((mut h, _tmp, repo)) = editor(vec![model("robot", "models/robot")]) else {
        return;
    };
    assert_eq!(pictures(&mut h, 5), 0, "nothing moves");
    let set = |h: &mut Harness<'static, App>, f: &dyn Fn(&mut ModelComponent)| {
        let e = h.state_mut().doc.scene.get_mut(&[0]).unwrap();
        f(e.model.as_mut().unwrap());
        h.run_steps(2);
    };

    let clips = &h.state().project.models["models/robot"].clips;
    let clip = AnimComponent {
        clip: clips[0].clone(),
        speed: 1.0,
    };
    set(&mut h, &|m| m.anim = Some(clip.clone()));
    let one = h.state().scene_view.pixels();
    assert_eq!(pictures(&mut h, 12), 12, "a clip plays");
    assert!(one != h.state().scene_view.pixels(), "and is seen to");
    h.state_mut().animate = false;
    h.run_steps(2);
    assert_eq!(pictures(&mut h, 5), 0, "paused");
    h.state_mut().animate = true;
    set(&mut h, &|m| m.anim = None);
    assert_eq!(pictures(&mut h, 5), 0, "it plays no more");

    let put = |h: &mut Harness<'static, App>, def: MaterialDef| {
        let lib = &mut h.state_mut().lib;
        lib.materials.insert("materials/kept".into(), def);
    };
    put(&mut h, MaterialDef::default());
    set(&mut h, &|m| m.material = Some("materials/kept".into()));
    assert_eq!(pictures(&mut h, 5), 0, "a still material");
    let before = h.state().scene_view.pixels();
    put(
        &mut h,
        MaterialDef {
            tint: [255, 40, 40, 255],
            ..Default::default()
        },
    );
    assert_eq!(pictures(&mut h, 5), 1, "a tint is changed");
    assert!(before != h.state().scene_view.pixels(), "and shows");
    put(
        &mut h,
        MaterialDef {
            uv_scroll: (0.5, 0.0),
            ..Default::default()
        },
    );
    h.run_steps(2);
    assert_eq!(pictures(&mut h, 5), 5, "a texture scrolls");
    let liquid = MaterialDef {
        liquid: Some(Default::default()),
        ..Default::default()
    };
    put(&mut h, liquid);
    h.run_steps(2);
    assert_eq!(pictures(&mut h, 5), 5, "a liquid flows");
    drop(h);
    leave_temp_project(&repo);
}

/// A model baked again with another box is picked by that box.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn picking_follows_a_model_baked_again() {
    let Some((mut h, _tmp, repo)) = editor(vec![model("box", "models/crate")]) else {
        return;
    };
    let above = trino_core::Vec3::new(0.0, 2.6, 0.0);
    let at = crate::ui_tests_shell::scene_proj(&h)
        .project(above)
        .unwrap();
    h.hover_at(at);
    h.run_steps(2);
    assert_eq!(h.state().scene_view.hovered(), None);
    let project = &mut h.state_mut().project;
    let asset = project.models.get_mut("models/crate").unwrap();
    assert!(asset.max[1] < 2.0);
    asset.max[1] = 3.0;
    project.generation += 1;
    h.run_steps(2);
    assert_eq!(h.state().scene_view.hovered(), Some(&[0][..]));
    drop(h);
    leave_temp_project(&repo);
}

/// The Game view shows the variants of the console it simulates, and the PC's
/// again when it goes back to it, with no edit between. Nothing of a large
/// scene is resolved for it behind another tab, and it is up to date when it
/// comes to the front.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_game_view_goes_to_a_console_and_back() {
    let mut hidden = model("robot", "models/robot");
    hidden.platforms = PlatformVariants {
        n64: Some(Variant {
            visible: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    };
    let Some((mut h, _tmp, repo)) = editor(vec![model("box", "models/crate"), hidden]) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(3);
    let shown = |h: &mut Harness<'static, App>, profile| {
        let app = h.state_mut();
        let base = trino_core::HwTier::Base;
        app.game_view.set_profile_tier(profile, base, &app.project);
        h.run_steps(2);
        let app = h.state();
        let target = app.game_view.target();
        let lib = &*app.lib;
        let all = trino_scene::resolve_for(&app.doc.scene, lib, 0.0, target);
        assert_eq!(app.resolved_game, all, "{target:?}");
        app.resolved_game.items.len()
    };
    assert_eq!(shown(&mut h, SimProfile::N64), 1);
    assert_eq!(shown(&mut h, SimProfile::Native), 2);
    assert_eq!(shown(&mut h, SimProfile::N3ds), 2);
    assert_eq!(shown(&mut h, SimProfile::N64), 1);
    assert_eq!(shown(&mut h, SimProfile::Native), 2);

    let mut many = Entity::new("many");
    let one = |i| Entity::new(format!("empty {i}"));
    many.children = (0..crate::later::IN_FRAME).map(one).collect();
    h.state_mut().doc.scene.entities.push(many);
    for profile in [SimProfile::Native, SimProfile::N64] {
        let items = shown(&mut h, profile);
        h.state_mut().cmds.push(Cmd::FocusTab(Tab::Scene));
        h.run_steps(3);
        let new = model("more", "models/crate");
        h.state_mut().doc.scene.entities.push(new);
        h.run_steps(3);
        assert_eq!(h.state().resolved_game.items.len(), items, "nobody sees it");
        h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
        h.run_steps(3);
        assert_eq!(shown(&mut h, profile), items + 1);
        h.state_mut().doc.undo();
    }
    drop(h);
    leave_temp_project(&repo);
}

/// The marks of the colliders, kept as a picture, are made again when a room's
/// physics are unloaded and when the assets are baked again; the budget's
/// line of the colliders, when there is one more.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn marks_and_the_collision_line_follow_what_they_are_of() {
    let solid = |name: &str| {
        let mut e = Entity::new(name);
        e.collider = Some(ColliderComponent {
            shape: ShapeDef::Box { size: [1.0; 3] },
            ..Default::default()
        });
        e
    };
    let mut room = Entity::new("room");
    room.vis = Some(VisComponent::Cell {
        size: [8.0; 3],
        groups: Vec::new(),
    });
    room.children = vec![solid("a"), solid("b")];
    let Some((mut h, _tmp, repo)) = editor(vec![room, solid("c")]) else {
        return;
    };
    let view = &mut h.state_mut().scene_view;
    view.keep_marks(0);
    view.show_colliders = true;
    settle(&mut h);
    assert_eq!(h.state().scene_view.marks_made(), 0, "still");
    h.state_mut().physics_cells = !1;
    h.step();
    assert!(h.state().scene_view.marks_made() >= 3, "a room unloaded");
    h.run_steps(3);
    assert_eq!(h.state().scene_view.marks_made(), 0, "still");
    h.state_mut().project.generation += 1;
    h.step();
    assert!(h.state().scene_view.marks_made() >= 3, "baked again");

    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    let app = h.state_mut();
    let base = trino_core::HwTier::Base;
    app.game_view
        .set_profile_tier(SimProfile::N64, base, &app.project);
    h.run_steps(12);
    let line = |h: &Harness<'static, App>| {
        let app = h.state();
        let target = app.game_view.target();
        assert_eq!(target, Target::N64);
        let now = crate::budget::collision_line(&app.resolved_game, &app.project, target);
        let kept = app.game_view.kept_collision_line();
        assert_eq!(kept, now.as_ref().map(|l| l.0.as_str()));
        now.unwrap().0
    };
    let three = line(&h);
    h.state_mut().doc.scene.entities.push(solid("d"));
    h.run_steps(2);
    assert_ne!(line(&h), three);
    drop(h);
    leave_temp_project(&repo);
}
