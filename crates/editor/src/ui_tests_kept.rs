//! What is kept from one frame to the next (issue #329) is made again when
//! what it was made from changes: a test for each thing it can change by, and
//! the frames in between that make nothing. Small scenes; the work on a large
//! one is counted in [`crate::ui_tests_large`].
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui;
use egui_kittest::{Harness, kittest::Queryable as _};
use trino_platform_pc::SimProfile;
use trino_scene::{
    AnimComponent, ColliderComponent, Entity, LodDef, MaterialDef, ModelComponent,
    PlatformVariants, Prefab, PrefabInstance, Scene, ShapeDef, Target, Variant, VisComponent,
};

use crate::app::{App, Cmd, Tab};
use crate::large_scene::settle;
use crate::ui_tests::{click, leave_temp_project, temp_project_app_timed};

pub(crate) type Window = (Harness<'static, App>, tempfile::TempDir, std::path::PathBuf);

/// The editor on a scene of these entities, looking at the origin.
pub(crate) fn editor(entities: Vec<Entity>) -> Option<Window> {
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

/// A doorway's `stand_in` card covers a room that is not loaded, which a game
/// does and an artist must not see: the Scene view draws it only while its
/// portal is selected (and its door is not previewed open), in a prefab's own
/// view too; a prefab's picture never has it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_doorways_card_is_drawn_only_while_its_door_is_selected() {
    let doorway = r#"
        (name: "street", transform: (pos: (0, 0, 50), rot: (0, 0, 0), scale: (1, 1, 1)),
         vis: Some(Cell(size: (1, 1, 1), exterior: true))),
        (name: "room", transform: (pos: (0, 0, 2), rot: (0, 0, 0), scale: (1, 1, 1)),
         vis: Some(Cell(size: (4, 3, 4)))),
        (name: "door", transform: (pos: (0, 0, 0), rot: (0, 0, 0), scale: (2, 2, 0.2)),
         model: Some((path: "models/crate")),
         vis: Some(Portal(size: (1, 1, 1), a: "room", b: "street", open: false,
             stand_in: true))),"#;
    let size = egui::vec2(1600.0, 1000.0);
    let opened = temp_project_app_timed(size, 1.0 / 60.0, |_, to| {
        let scene = format!("(version: 18, name: \"kept\", entities: [{doorway}])");
        std::fs::write(to.join("scenes/kept.scene.ron"), scene).unwrap();
        let prefab = format!("(version: 15, root: (name: \"doorway\", children: [{doorway}]))");
        std::fs::write(to.join("prefabs/doorway.prefab.ron"), prefab).unwrap();
    });
    let Some((mut h, _tmp, repo)) = opened else {
        return;
    };
    let look = |h: &mut Harness<'static, App>| {
        let from = trino_core::Vec3::new(0.0, 1.5, -9.0);
        let cam = &mut h.state_mut().scene_view.cam;
        cam.look_from(from, trino_core::Vec3::ZERO);
        settle(h);
    };
    let picture = |h: &mut Harness<'static, App>, select: Option<Vec<usize>>| {
        h.state_mut().cmds.push(Cmd::Select(select));
        h.run_steps(2);
        // (Longer than a new selection's glow.)
        std::thread::sleep(std::time::Duration::from_millis(700));
        h.run_steps(2);
        h.state().scene_view.pixels()
    };
    let file = std::path::PathBuf::from("scenes/kept.scene.ron");
    h.state_mut().cmds.push(Cmd::OpenScene(file));
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.name, "kept");
    look(&mut h);
    let shut = picture(&mut h, None);
    let asked = picture(&mut h, Some(vec![2]));
    assert!(asked != shut, "the selected door's card shows");
    assert!(picture(&mut h, Some(vec![1])) == shut, "not another's");
    assert!(picture(&mut h, Some(vec![2])) == asked);
    assert!(picture(&mut h, None) == shut, "it goes with the selection");
    h.state_mut().doors.all = true;
    assert!(
        picture(&mut h, Some(vec![2])) == shut,
        "the door is shown open"
    );
    h.state_mut().doors.all = false;
    // The card is all the difference: without its model, nothing is drawn.
    h.state_mut().doc.scene.get_mut(&[2]).unwrap().model = None;
    assert!(picture(&mut h, None) == shut, "nothing else is there");

    // The prefab's own view.
    let prefab = "prefabs/doorway".to_string();
    h.state_mut().cmds.push(Cmd::EditPrefab(prefab.clone()));
    h.run_steps(3);
    assert!(h.state().doc.is_prefab());
    look(&mut h);
    let shut = picture(&mut h, None);
    assert!(
        picture(&mut h, Some(vec![0, 2])) != shut,
        "shows in the prefab"
    );
    assert!(picture(&mut h, None) == shut);

    // The prefab's picture in the assets.
    let mut placed = Scene::new("thumb");
    let mut one = Entity::new("p");
    one.prefab = Some(trino_scene::PrefabInstance::new(prefab));
    placed.entities.push(one);
    let app = h.state_mut();
    let mut items = trino_scene::resolve(&placed, &app.lib, 0.0).items;
    let card = app.thumbs.items(&items, &app.project);
    for item in items.iter_mut().filter(|i| i.stand_in()) {
        item.model = None;
    }
    assert!(
        card == app.thumbs.items(&items, &app.project),
        "no card in it"
    );
    drop(h);
    leave_temp_project(&repo);
}

/// A still view is drawn again by each thing that changes its picture: what
/// shows then is what a picture drawn anew does.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_still_view_shows_each_change_of_its_picture() {
    let mut crated = model("box", "models/crate");
    crated.model.as_mut().unwrap().lod = vec![LodDef {
        distance: 100.0,
        ..Default::default()
    }]
    .into();
    let robot = model("robot", "models/robot").at([2.5, 0.0, 0.0]);
    let Some((mut h, _tmp, repo)) = editor(vec![crated, robot]) else {
        return;
    };
    let drawn = |h: &Harness<'static, App>, tab| match tab {
        Tab::Game => h.state().game_view.pixels(),
        _ => h.state().scene_view.pixels(),
    };
    let shown = |h: &mut Harness<'static, App>, tab, what: &str| {
        h.run_steps(2);
        let shown = drawn(h, tab);
        let app = h.state_mut();
        let view = match tab {
            Tab::Game => &mut app.game_view,
            _ => &mut app.scene_view,
        };
        view.upload(&app.project, &[]);
        h.step();
        assert!(shown == drawn(h, tab), "{what}: an old picture");
        shown
    };
    let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
    // (Looked for frame by frame: a slow one may be longer than it lasts.)
    let comes = |h: &mut Harness<'static, App>, tab, before: &Vec<u8>| {
        (0..4).any(|_| {
            h.step();
            drawn(h, tab) != *before
        })
    };

    let grid = shown(&mut h, Tab::Scene, "still");
    click(&mut h, "View");
    click(&mut h, "Grid");
    assert!(!h.state().scene_view.show_grid);
    let still = shown(&mut h, Tab::Scene, "View > Grid");
    assert!(still != grid, "the grid goes");

    h.state_mut().cmds.push(Cmd::Select(Some(vec![0])));
    assert!(comes(&mut h, Tab::Scene, &still), "what is selected glows");
    // (Longer than the glow, in one frame.)
    wait(700);
    assert!(shown(&mut h, Tab::Scene, "the glow is over") == still);

    h.state_mut().lod_preview = Some((vec![0], 200.0));
    let culled = shown(&mut h, Tab::Scene, "a LOD preview");
    assert!(culled != still, "culled that far");
    h.state_mut().lod_preview = None;
    assert!(shown(&mut h, Tab::Scene, "no LOD preview") == still);

    // The Inspector edits both, and an undo takes both back (issue #330).
    h.state_mut().doc.select_many(vec![vec![0], vec![1]]);
    h.run_steps(2);
    wait(700);
    assert!(shown(&mut h, Tab::Scene, "two selected") == still);
    let at = h.get_by_label("Position Y").rect().center();
    h.hover_at(at);
    h.run_steps(2);
    h.drag_at(at);
    h.step();
    let mut last = still.clone();
    for i in 1..4 {
        h.hover_at(at + egui::vec2(20.0 * i as f32, 0.0));
        let now = shown(&mut h, Tab::Scene, "two are dragged");
        assert!(now != last, "both have moved on");
        last = now;
    }
    h.drop_at(at + egui::vec2(60.0, 0.0));
    h.run_steps(3);
    let y = |h: &Harness<'static, App>, i| h.state().doc.scene.get(&[i]).unwrap().transform.pos[1];
    assert!(y(&h, 0) != 0.0 && y(&h, 0) == y(&h, 1));
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(2);
    wait(700);
    assert!(shown(&mut h, Tab::Scene, "undone") == still);

    let clips = &h.state().project.models["models/robot"].clips;
    let clip = clips[0].clone();
    let e = h.state_mut().doc.scene.get_mut(&[1]).unwrap();
    e.model.as_mut().unwrap().anim = Some(AnimComponent { clip, speed: 1.0 });
    h.run_steps(2);
    wait(300);
    h.run_steps(2);
    assert!(drawn(&h, Tab::Scene) != still, "a clip plays");
    h.state_mut().animate = false;
    let paused = shown(&mut h, Tab::Scene, "paused");
    assert!(paused == still, "at rest");

    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    settle(&mut h);
    // The view glows what is selected when it first shows it. On a busy
    // machine that is late in the settling, and the glow outlasts it.
    wait(700);
    let game = shown(&mut h, Tab::Game, "a still game");
    let app = h.state_mut();
    let keys = crate::audio::CaptionKeys {
        seconds: Some(0.5),
        ..Default::default()
    };
    let place = trino_core::access::CaptionPlace::Bottom;
    let settings = app.access.preview;
    app.access
        .caption
        .show("a caption", &keys, place, &settings);
    assert!(comes(&mut h, Tab::Game, &game), "a caption shows");
    for _ in 0..500 {
        if h.state().access.caption.queue.is_empty() {
            break;
        }
        wait(20);
        h.step();
    }
    assert!(h.state().access.caption.queue.is_empty());
    assert!(shown(&mut h, Tab::Game, "the caption is over") == game);
    drop(h);
    leave_temp_project(&repo);
}

/// The Game view of a console is drawn on every frame when what moves is an
/// entity that only the console shows: a clip, a texture, water.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn what_only_a_console_shows_moves_in_its_view() {
    let mut only = model("robot", "models/robot");
    only.visible = false;
    only.platforms = PlatformVariants {
        n64: Some(Variant {
            visible: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let Some((mut h, _tmp, repo)) = editor(vec![model("box", "models/crate"), only]) else {
        return;
    };
    let clips = &h.state().project.models["models/robot"].clips;
    let clip = AnimComponent {
        clip: clips[0].clone(),
        speed: 1.0,
    };
    for (name, def) in [
        (
            "materials/scrolls",
            MaterialDef {
                uv_scroll: (0.5, 0.0),
                ..Default::default()
            },
        ),
        (
            "materials/flows",
            MaterialDef {
                water: Some(Default::default()),
                ..Default::default()
            },
        ),
    ] {
        h.state_mut().lib.materials.insert(name.into(), def);
    }
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(3);
    // The pictures of five frames, once the entity is as `f` leaves it.
    let pictures = |h: &mut Harness<'static, App>, f: &dyn Fn(&mut ModelComponent)| {
        let e = h.state_mut().doc.scene.get_mut(&[1]).unwrap();
        f(e.model.as_mut().unwrap());
        h.run_steps(3);
        let from = h.state().game_view.pictures;
        h.run_steps(5);
        h.state().game_view.pictures - from
    };
    for (profile, moving) in [(SimProfile::N64, 5), (SimProfile::Native, 0)] {
        let app = h.state_mut();
        let base = trino_core::HwTier::Base;
        app.game_view.set_profile_tier(profile, base, &app.project);
        assert_eq!(pictures(&mut h, &|m| m.anim = Some(clip.clone())), moving);
        assert_eq!(pictures(&mut h, &|m| m.anim = None), 0, "still");
        for name in ["materials/scrolls", "materials/flows"] {
            let put = |m: &mut ModelComponent| m.material = Some(name.into());
            assert_eq!(pictures(&mut h, &put), moving, "{name}");
        }
        assert_eq!(pictures(&mut h, &|m| m.material = None), 0, "still");
    }
    drop(h);
    leave_temp_project(&repo);
}

/// The rows of an instance open in the Hierarchy are its prefab's as the
/// library has it now, with no edit of the scene.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_rows_of_an_instance_follow_its_prefab() {
    let gate = |part: &str| {
        let mut root = Entity::new("Gate");
        root.children.push(Entity::new(part));
        Prefab::new(root)
    };
    let mut placed = Entity::new("placed");
    placed.prefab = Some(PrefabInstance::new("prefabs/kept"));
    let Some((mut h, _tmp, repo)) = editor(vec![placed]) else {
        return;
    };
    let app = h.state_mut();
    app.lib.prefabs.insert("prefabs/kept".into(), gate("leaf"));
    app.expanded.insert(vec![0]);
    h.run_steps(3);
    assert!(h.query_by_label("leaf, a part").is_some());
    let lib = &mut h.state_mut().lib;
    lib.prefabs.insert("prefabs/kept".into(), gate("hinge"));
    h.run_steps(3);
    assert!(h.query_by_label("hinge, a part").is_some(), "the new part");
    assert!(
        h.query_by_label("leaf, a part").is_none(),
        "not the one before"
    );
    drop(h);
    leave_temp_project(&repo);
}

/// A model baked again with another shape is picked by that shape.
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
    assert!(h.state().project.models["models/crate"].max[1] < 2.0);
    let v = |x: f32, y: f32| trino_core::Vec3::new(x, y, 0.0);
    let tall =
        crate::ui_tests_picking::quad(v(-0.5, -0.5), v(0.5, -0.5), v(0.5, 3.0), v(-0.5, 3.0));
    crate::ui_tests_picking::shape(h.state_mut(), "models/crate", &tall);
    h.run_steps(2);
    assert_eq!(h.state().scene_view.hovered(), Some(&[0][..]));
    drop(h);
    leave_temp_project(&repo);
}

/// The Game view shows the variants of the console it simulates, and the PC's
/// again when it goes back to it, with no edit between; and an edit that a
/// command resolved before the frame did. Nothing of a large scene is
/// resolved for it behind another tab, and it is up to date when it comes to
/// the front.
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

    // (The second command resolves what the first one edited.)
    let twice = [Cmd::Duplicate(vec![0]), Cmd::Focus(vec![0])];
    h.state_mut().cmds.extend(twice);
    assert_eq!(shown(&mut h, SimProfile::Native), 3);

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
        exterior: false,
        environment: None,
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
