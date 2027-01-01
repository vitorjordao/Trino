//! The Kit tab (issue #370): a room of eight parts placed by their sockets
//! with clicks in the Scene view, one replaced by another of its kind, a
//! variant changed by its key, and all of it undone a step at a time.

// (The editor places the sound kit: the mutations are `kit check`'s.)
#[allow(dead_code)]
#[path = "../../../xtask/tests/kit_fixture/mod.rs"]
mod kit_fixture;

use eframe::egui;
use trino_core::Vec3;
use trino_scene::Scene;

use crate::app::{Cmd, Tab};
use crate::gizmo::OrbitCam;
use crate::ui_tests::{click, leave_temp_project, temp_project_app_with, wait_for};
use crate::ui_tests_picking::{click_at, on_screen};

/// Each entity's prefab, place and yaw.
fn placed(scene: &Scene) -> Vec<(String, [f32; 3], f32)> {
    scene
        .entities
        .iter()
        .filter_map(|e| {
            let prefab = e.prefab.as_ref()?.path.clone();
            Some((prefab, e.transform.pos, e.transform.rot[1]))
        })
        .collect()
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_room_of_eight_parts_is_placed_replaced_and_undone() {
    let text = Scene::new("room").to_ron();
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, move |_, project| {
        // (The fixture's alone: the engine's has a `wall 1` of its own.)
        std::fs::remove_dir_all(project.join("kits")).unwrap();
        kit_fixture::grey_kit(project, kit_fixture::Mutation::None);
        std::fs::write(project.join("scenes/showcase.scene.ron"), text).unwrap();
    }) else {
        return;
    };
    // From nearly overhead, so nothing placed hides the next spot.
    let cam = &mut h.state_mut().scene_view.cam;
    *cam = OrbitCam::default();
    cam.look_from(Vec3::new(0.0, 30.0, -4.0), Vec3::new(0.0, 0.0, 3.0));
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Kit));
    h.run_steps(6);
    assert_eq!(crate::kit::names(h.state()), ["grey"]);
    wait_for(&mut h, "the kit's parts", |app| app.kit.ready());

    // Where the pointer goes, what is picked, where it lands.
    let room: [(&str, [f32; 3], [f32; 3]); 8] = [
        ("wall 1", [0.2, 0.0, 0.1], [0.0, 0.0, 0.0]),
        ("corner 1", [3.0, 0.0, 0.4], [3.0, 0.0, 0.0]),
        ("wall 1", [3.1, 0.0, 3.2], [3.0, 0.0, 3.0]),
        ("corner 1", [2.8, 0.0, 6.0], [3.0, 0.0, 6.0]),
        ("wall 1", [0.1, 0.0, 6.2], [0.0, 0.0, 6.0]),
        ("corner 1", [-3.0, 0.0, 5.7], [-3.0, 0.0, 6.0]),
        ("wall 1", [-3.2, 0.0, 2.9], [-3.0, 0.0, 3.0]),
        ("corner 1", [-2.9, 0.0, 0.2], [-3.0, 0.0, 0.0]),
    ];
    for (i, (button, pointer, lands)) in room.into_iter().enumerate() {
        click(&mut h, button);
        h.run_steps(3);
        assert!(h.state().kit.armed.is_some(), "{button}");
        let at = on_screen(&h, pointer);
        click_at(&mut h, at);
        let scene = &h.state().doc.scene;
        assert_eq!(scene.entities.len(), i + 1, "part {i}");
        let pos = scene.entities[i].transform.pos;
        let off = (0..3)
            .map(|k| (pos[k] - lands[k]).abs())
            .fold(0.0, f32::max);
        assert!(off < 1e-3, "part {i} at {pos:?}, not {lands:?}");
    }
    let built = placed(&h.state().doc.scene);

    // The wall at the far end becomes the wall with the door.
    h.state_mut().cmds.push(Cmd::Select(Some(vec![4])));
    h.run_steps(3);
    click(&mut h, "wall_door 1");
    h.run_steps(3);
    click(&mut h, "Replace selected");
    h.run_steps(3);
    let with_door = placed(&h.state().doc.scene);
    assert_eq!(with_door.len(), 8);
    let door = &with_door.iter().find(|p| p.0 == "prefabs/grey/wall_door");
    assert_eq!(
        door.map(|d| (d.1, d.2)),
        Some((built[4].1, built[4].2)),
        "{with_door:?}"
    );
    assert!(h.state().kit.armed.is_none());
    let part = |h: &egui_kittest::Harness<'static, crate::app::App>| {
        let e = &h.state().doc.scene.entities[4];
        e.kit.as_ref().map(|k| (k.kit.clone(), k.part.clone()))
    };
    assert_eq!(part(&h), Some(("kits/grey".into(), "wall_door".into())));

    // Another variant of the first wall, by its key.
    h.state_mut().cmds.push(Cmd::Select(Some(vec![0])));
    h.run_steps(3);
    h.key_press(egui::Key::B);
    h.run_steps(3);
    assert_eq!(
        h.state().doc.scene.entities[0]
            .prefab
            .as_ref()
            .unwrap()
            .path,
        "prefabs/grey/wall_b"
    );

    // Arrange › Loosen writes a seed and limits on it, one step of undo.
    let loose = |h: &egui_kittest::Harness<'static, crate::app::App>| {
        h.state().doc.scene.entities[0].loosen
    };
    h.state_mut()
        .cmds
        .push(Cmd::Kit(crate::kit::KitCmd::Loosen));
    h.run_steps(3);
    assert!(loose(&h).is_some_and(|l| l.turn > 0.0 && l.offset > 0.0));
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert!(loose(&h).is_none());

    // One step each: the variant, the door, then a part at a time.
    let undo = |h: &mut egui_kittest::Harness<'static, crate::app::App>| {
        h.state_mut().cmds.push(Cmd::Undo);
        h.run_steps(3);
        placed(&h.state().doc.scene)
    };
    assert_eq!(undo(&mut h), with_door);
    assert_eq!(undo(&mut h), built);
    for left in (0..8).rev() {
        assert_eq!(undo(&mut h), built[..left]);
    }
    drop(h);
    leave_temp_project(&repo);
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_kit_edited_outside_is_read_again() {
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, move |_, project| {
        kit_fixture::grey_kit(project, kit_fixture::Mutation::None);
    }) else {
        return;
    };
    h.run_steps(3);
    let snap = |app: &crate::app::App| app.lib.kits["kits/grey"].snap;
    assert_eq!(snap(h.state()), 1.5);
    let text = std::fs::read_to_string("kits/grey.kit.ron").unwrap();
    assert!(text.contains("snap: 1.5"), "{text}");
    let generation = h.state().project.generation;
    std::fs::write("kits/grey.kit.ron", text.replace("snap: 1.5", "snap: 1.25")).unwrap();
    // `kits/` is also one of the products' folders: the library must follow,
    // not only what is made from it.
    wait_for(&mut h, "the kit to be read again", |app| snap(app) == 1.25);
    assert!(h.state().project.generation > generation);
    drop(h);
    leave_temp_project(&repo);
}

/// What a move of the pointer costs among 10,000 parts (printed, and held to
/// one frame at 60 fps once the scene has been walked).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_pointer_moves_over_ten_thousand_parts() {
    let mut scene = Scene::new("walls");
    for i in 0..10_000 {
        let mut e = trino_scene::Entity::new(format!("wall-{i}"));
        e.prefab = Some(trino_scene::PrefabInstance::new("prefabs/grey/wall_a"));
        // Rows of walls side by side, 6 m apart.
        e.transform.pos = [(i % 100) as f32 * 3.0, 0.0, (i / 100) as f32 * 6.0];
        scene.entities.push(e);
    }
    let text = scene.to_ron();
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, move |_, project| {
        kit_fixture::grey_kit(project, kit_fixture::Mutation::None);
        std::fs::write(project.join("scenes/showcase.scene.ron"), text).unwrap();
    }) else {
        return;
    };
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.entities.len(), 10_000);
    h.state_mut()
        .cmds
        .push(Cmd::Kit(crate::kit::KitCmd::Arm("wall".into(), 0)));
    h.run_steps(3);
    wait_for(&mut h, "the kit's parts", |app| app.kit.ready());
    let mut moves = Vec::new();
    let mut first = 0.0;
    for i in 0..101 {
        // Down at a free spot past the end of a row.
        let from = Vec3::new(150.0, 30.0, 270.0);
        let to = Vec3::new(300.2 + (i % 5) as f32 * 0.1, 0.0, 300.0);
        let dir = (to - from).normalized();
        let start = std::time::Instant::now();
        let (at, snap) = crate::kit::aim(h.state_mut(), from, dir);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        assert!(at.is_some() && snap.is_some());
        match i {
            0 => first = ms,
            _ => moves.push(ms),
        }
    }
    moves.sort_by(f64::total_cmp);
    let (median, worst) = (moves[50], moves[99]);
    println!("KIT_POINTER: first {first:.2} ms, then median {median:.2} ms, worst {worst:.2} ms");
    assert!(median < 16.6, "{median}");
    drop(h);
    leave_temp_project(&repo);
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn replacing_a_part_leaves_the_one_under_it_what_it_was() {
    let wall = "prefab: Some((path: \"prefabs/grey/wall_a\")), \
                kit: Some((kit: \"kits/grey\", part: \"wall\"))";
    let text = format!(
        "(version: 18, name: \"two\", entities: [(name: \"outer\", {wall}, \
         children: [(name: \"inner\", {wall})])])"
    );
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, move |_, project| {
        kit_fixture::grey_kit(project, kit_fixture::Mutation::None);
        std::fs::write(project.join("scenes/showcase.scene.ron"), text).unwrap();
    }) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Kit));
    h.run_steps(6);
    h.state_mut()
        .cmds
        .push(Cmd::SelectMany(vec![vec![0], vec![0, 0]]));
    h.run_steps(3);
    click(&mut h, "wall_door 1");
    h.run_steps(3);
    click(&mut h, "Replace selected");
    h.run_steps(3);
    let outer = &h.state().doc.scene.entities[0];
    let what = |e: &trino_scene::Entity| {
        let prefab = e.prefab.as_ref().map(|p| p.path.clone());
        (prefab, e.kit.as_ref().map(|k| k.part.clone()))
    };
    let of = |prefab: &str, part: &str| (Some(format!("prefabs/grey/{prefab}")), Some(part.into()));
    assert_eq!(what(outer), of("wall_door", "wall_door"));
    assert_eq!(what(&outer.children[0]), of("wall_a", "wall"));
    leave_temp_project(&repo);
}
