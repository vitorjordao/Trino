//! Headless flows of the editor's shell: the menus, scenes (open, tabs,
//! Save As, Revert, the first scene a project opens), leaving with
//! unsaved edits, the Scene view's tools. With the helpers of
//! [`crate::ui_tests`], `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests -- --ignored --test-threads=1
//! ```

use std::path::{Path, PathBuf};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::{App, AssetSel, Cmd, Leave, Tab};
use crate::dialogs::Dialog;
use crate::ui_tests::{
    click, find, leave_temp_project, temp_project_app, temp_project_app_timed,
    temp_project_app_with, wait_for,
};

fn run(h: &mut Harness<'static, App>, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(3);
}

fn errors(h: &Harness<'static, App>) -> usize {
    h.state().log.counts().1
}

/// A copy of the showcase scene under `rel`, named `name`.
fn scene_copy(project: &Path, rel: &str, name: &str) {
    let text = std::fs::read_to_string(project.join("scenes/showcase.scene.ron")).unwrap();
    let mut scene = trino_scene::Scene::from_ron(&text).unwrap();
    scene.name = name.into();
    let path = project.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, scene.to_ron()).unwrap();
}

/// File › Open Scene lists every scene (subfolders too) and filters as
/// you type; opening keeps the scene that was in front in its tab, edits
/// and Scene view included; New Scene and Save As never write over a file
/// or drop a document; Revert loads the file again, undoably; a scene in a
/// background tab follows its file.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn scenes_open_in_tabs_save_as_and_revert() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, p| {
        scene_copy(p, "scenes/levels/world-1/deep.scene.ron", "deep");
    }) else {
        return;
    };
    let showcase = PathBuf::from("scenes/showcase.scene.ron");
    let deep = PathBuf::from("scenes/levels/world-1/deep.scene.ron");
    assert_eq!(h.state().doc.path, showcase);
    assert_eq!(
        h.state().title(),
        format!(
            "{} - {} - Trino Editor",
            h.state().doc.scene.name,
            h.state().project_name
        )
    );

    // The picker, from the File menu: both scenes, the nested one too.
    click(&mut h, "File");
    click(&mut h, "Open Scene…");
    {
        let pick = h.state().scene_picker.as_ref().expect("the picker shows");
        assert!(pick.scenes.contains(&deep) && pick.scenes.contains(&showcase));
    }
    crate::layout_audit::assert_clean(&mut h, egui::vec2(1600.0, 1000.0), true, "scene picker");
    // Typing filters; Enter opens the row under the cursor.
    h.state_mut().scene_picker.as_mut().unwrap().filter = "world deep".into();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().scene_picker.is_none());
    assert_eq!(h.state().doc.path, deep);
    assert_eq!(h.state().doc.scene.name, "deep");
    assert_eq!(h.state().open_docs.len(), 1);
    assert_eq!(h.state().open_docs[0].path, showcase);

    // Each scene keeps its own Scene view: frame something here, go back,
    // return, and the view is the one that was left.
    h.run_steps(40);
    h.state_mut().scene_view.cam.look_from(
        trino_core::Vec3::new(9.0, 7.0, -3.0),
        trino_core::Vec3::new(1.0, 0.5, 2.0),
    );
    // (The view eases to where it was sent.)
    h.run_steps(60);
    let here = h.state().scene_view.cam;
    run(&mut h, Cmd::SwitchScene(0));
    assert_eq!(h.state().doc.path, showcase);
    let there = h.state().scene_view.cam;
    assert!((there.eye() - here.eye()).dot(there.eye() - here.eye()) > 0.01);
    run(
        &mut h,
        Cmd::OpenScene(PathBuf::from("./scenes/levels/world-1/deep.scene.ron")),
    );
    assert_eq!(
        h.state().doc.path,
        deep,
        "one tab per file, however it is spelled"
    );
    assert_eq!(h.state().open_docs.len(), 1);
    let back = h.state().scene_view.cam;
    assert!((back.eye() - here.eye()).dot(back.eye() - here.eye()) < 1e-4);

    // A scene that fails to open leaves everything as it was.
    std::fs::write(tmp.path().join("scenes/broken.scene.ron"), "Scene(oops").unwrap();
    let before = errors(&h);
    run(&mut h, Cmd::OpenScene("scenes/broken.scene.ron".into()));
    assert_eq!(errors(&h), before + 1);
    assert_eq!(h.state().doc.path, deep);
    assert_eq!(h.state().open_docs.len(), 1);

    // New Scene with unsaved edits in front: those stay in their tab,
    // unsaved (nothing is written behind the user's back).
    let disk = std::fs::read_to_string(tmp.path().join(&deep)).unwrap();
    h.state_mut().doc.scene.entities[0].name = "edited-here".into();
    h.run_steps(2);
    assert!(h.state().title().starts_with("deep* - "));
    run(&mut h, Cmd::NewScene("fresh".into()));
    assert_eq!(h.state().doc.path, PathBuf::from("scenes/fresh.scene.ron"));
    assert!(tmp.path().join("scenes/fresh.scene.ron").is_file());
    let kept = h
        .state()
        .open_docs
        .iter()
        .find(|d| d.path == deep)
        .expect("deep stays open");
    assert!(kept.dirty());
    assert_eq!(kept.scene.entities[0].name, "edited-here");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join(&deep)).unwrap(),
        disk
    );

    // New Scene from inside a prefab: the scene parked under it is kept.
    let prefab = h.state().lib.prefabs.keys().next().cloned().unwrap();
    run(&mut h, Cmd::EditPrefab(prefab));
    assert!(h.state().doc.is_prefab());
    run(&mut h, Cmd::NewScene("from-prefab".into()));
    assert!(!h.state().doc.is_prefab() && h.state().parked.is_none());
    assert!(
        h.state()
            .open_docs
            .iter()
            .any(|d| d.path == Path::new("scenes/fresh.scene.ron"))
    );

    // A name already taken: the dialog stays, with the reason and what was
    // typed, and nothing is written.
    run(
        &mut h,
        Cmd::Open(Dialog::SaveSceneAs {
            name: "showcase".into(),
        }),
    );
    click(&mut h, "Save");
    assert!(h.state().dialog.is_some(), "the dialog stays open");
    let why = h.state().dialog_error.clone().expect("the reason shows");
    assert!(why.contains("already exists"), "{why}");
    assert_eq!(
        h.state().doc.path,
        PathBuf::from("scenes/from-prefab.scene.ron")
    );
    crate::layout_audit::assert_clean(&mut h, egui::vec2(1600.0, 1000.0), true, "save as error");
    // Corrected, it goes through: a new file, the old one untouched.
    if let Some(Dialog::SaveSceneAs { name }) = h.state_mut().dialog.as_mut() {
        *name = "renamed".into();
    }
    h.run_steps(2);
    click(&mut h, "Save");
    assert!(h.state().dialog.is_none() && h.state().dialog_error.is_none());
    assert_eq!(
        h.state().doc.path,
        PathBuf::from("scenes/renamed.scene.ron")
    );
    assert_eq!(h.state().doc.scene.name, "renamed");
    assert!(tmp.path().join("scenes/renamed.scene.ron").is_file());
    assert!(tmp.path().join("scenes/from-prefab.scene.ron").is_file());

    // Revert: the file's content again, and Ctrl+Z brings the edits back.
    h.state_mut().doc.scene.entities[0].name = "scratch".into();
    h.run_steps(2);
    assert!(h.state().doc.dirty());
    run(&mut h, Cmd::Revert);
    assert!(!h.state().doc.dirty());
    assert_eq!(h.state().doc.scene.entities[0].name, "spawn");
    run(&mut h, Cmd::Undo);
    assert_eq!(h.state().doc.scene.entities[0].name, "scratch");
    run(&mut h, Cmd::Revert);

    // A scene in a background tab follows its file (an agent editing it
    // while another scene is in front).
    assert!(h.state().open_docs.iter().any(|d| d.path == showcase));
    let text = std::fs::read_to_string(tmp.path().join(&showcase)).unwrap();
    let mut scene = trino_scene::Scene::from_ron(&text).unwrap();
    scene.entities[0].name = "written-by-an-agent".into();
    std::fs::write(tmp.path().join(&showcase), scene.to_ron()).unwrap();
    wait_for(&mut h, "the background tab's reload", |a| {
        a.open_docs
            .iter()
            .any(|d| d.path == showcase && d.scene.entities[0].name == "written-by-an-agent")
    });
    leave_temp_project(&repo);
}

/// A scene file that fails to parse is never replaced by an empty one:
/// the editor opens a new, unsaved scene under another name and says so.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scene_that_fails_to_parse_is_not_saved_over() {
    let broken = "Scene(\n    name: \"mine\",\n    entities: [ oops";
    let Some((mut h, tmp, repo)) = temp_project_app_with(egui::vec2(1280.0, 800.0), |_, p| {
        std::fs::write(p.join("scenes/showcase.scene.ron"), broken).unwrap();
    }) else {
        return;
    };
    let file = tmp.path().join("scenes/showcase.scene.ron");
    assert_ne!(
        h.state().doc.path,
        PathBuf::from("scenes/showcase.scene.ron")
    );
    assert_eq!(
        h.state().doc.path,
        PathBuf::from("scenes/untitled.scene.ron")
    );
    assert!(errors(&h) >= 2, "the parse error and what happened");
    h.state_mut()
        .doc
        .scene
        .entities
        .push(trino_scene::Entity::new("first"));
    h.run_steps(2);
    run(&mut h, Cmd::Save);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
    assert!(tmp.path().join("scenes/untitled.scene.ron").is_file());
    leave_temp_project(&repo);
}

/// Leaving with unsaved edits asks first: Cancel stays, Don't Save leaves
/// the files alone, Save writes every open document. Nothing unsaved:
/// no question.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn leaving_with_unsaved_edits_asks_first() {
    let size = egui::vec2(960.0, 600.0);
    let Some((mut h, tmp, repo)) = temp_project_app(size) else {
        return;
    };
    let file = tmp.path().join("scenes/showcase.scene.ron");
    let disk = std::fs::read_to_string(&file).unwrap();

    // Nothing unsaved: File › Open Project goes straight to the launcher.
    run(&mut h, Cmd::CloseProject);
    assert!(h.state().closing.is_none() && h.state().close_project);
    h.state_mut().close_project = false;

    h.state_mut().doc.scene.entities[0].name = "unsaved-edit".into();
    h.run_steps(2);
    assert_eq!(h.state().unsaved(), ["scenes/showcase.scene.ron"]);
    run(&mut h, Cmd::Quit);
    assert_eq!(h.state().closing, Some(Leave::Quit));
    crate::layout_audit::assert_clean(&mut h, size, true, "unsaved changes question");
    click(&mut h, "Cancel");
    assert!(h.state().closing.is_none());
    assert!(h.state().doc.dirty(), "Cancel keeps the edits");

    // Don't Save: on to the launcher, the file as it was.
    run(&mut h, Cmd::CloseProject);
    assert_eq!(h.state().closing, Some(Leave::Launcher));
    click(&mut h, "Don't Save");
    assert!(h.state().close_project && h.state().closing.is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), disk);
    h.state_mut().close_project = false;

    // Save: the edit is in the file, then it leaves.
    run(&mut h, Cmd::CloseProject);
    click(&mut h, "Save");
    assert!(h.state().close_project && !h.state().doc.dirty());
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("unsaved-edit")
    );
    h.state_mut().close_project = false;

    // Closing a background tab with edits asks as well (never a silent
    // save over a file someone may have changed meanwhile).
    let saved = std::fs::read_to_string(&file).unwrap();
    h.state_mut().doc.scene.entities[0].name = "tab-edit".into();
    h.run_steps(2);
    run(&mut h, Cmd::NewScene("second".into()));
    assert_eq!(h.state().open_docs.len(), 1, "showcase is a tab now");
    assert!(h.state().open_docs[0].dirty());
    run(&mut h, Cmd::CloseScene(0));
    assert_eq!(h.state().closing, Some(Leave::Tab));
    assert_eq!(
        h.state().closing_tab.as_deref(),
        Some(Path::new("scenes/showcase.scene.ron"))
    );
    assert_eq!(h.state().open_docs.len(), 1, "still open while it asks");
    // The scene's shortcuts wait for the answer: Ctrl+Z undoes nothing.
    let undo_before = h.state().doc.can_undo();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().doc.can_undo(), undo_before);
    click(&mut h, "Cancel");
    assert!(h.state().closing.is_none() && h.state().closing_tab.is_none());
    assert_eq!(h.state().open_docs.len(), 1, "Cancel keeps the tab");
    run(&mut h, Cmd::CloseScene(0));
    click(&mut h, "Don't Save");
    assert!(h.state().open_docs.is_empty() && h.state().closing.is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    // Save: the tab's edit is written, then it closes.
    run(
        &mut h,
        Cmd::OpenScene(PathBuf::from("scenes/showcase.scene.ron")),
    );
    h.state_mut().doc.scene.entities[0].name = "tab-saved".into();
    h.run_steps(2);
    run(&mut h, Cmd::SwitchScene(0));
    assert_eq!(h.state().doc.scene.name, "second");
    run(&mut h, Cmd::CloseScene(0));
    click(&mut h, "Save");
    assert!(h.state().open_docs.is_empty());
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("tab-saved")
    );
    // A clean tab closes without a question.
    run(
        &mut h,
        Cmd::OpenScene(PathBuf::from("scenes/showcase.scene.ron")),
    );
    run(&mut h, Cmd::CloseScene(0));
    assert!(h.state().open_docs.is_empty() && h.state().closing.is_none());
    leave_temp_project(&repo);
}

/// The menus follow Unity's layout, and GameObject's view commands move
/// things where the Scene view is: Create Empty (and Child), Move To
/// View, Align With View, the game camera to the view and back. Selecting
/// nothing (Esc, Shift+D, a click on empty space) shows the scene's
/// settings again, whatever asset was in the Inspector.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn unity_menus_and_view_commands() {
    use trino_core::Vec3;
    let size = egui::vec2(960.0, 600.0);
    let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    run(&mut h, Cmd::Select(None));
    // The bar, at the smallest window: every menu opens without leaving
    // it or covering another widget.
    for menu in [
        "File",
        "Edit",
        "Assets",
        "GameObject",
        "Window",
        "View",
        "Help",
    ] {
        click(&mut h, menu);
        crate::layout_audit::assert_clean(&mut h, size, true, &format!("{menu} menu"));
        egui::Popup::close_all(&h.ctx);
        h.run_steps(2);
    }

    // GameObject › Create Empty: a root, selected. Then a child of it,
    // from the menu (the entry needs a selection, as in Unity).
    let roots = h.state().doc.scene.entities.len();
    run(&mut h, Cmd::CreateEmpty(false));
    assert_eq!(h.state().doc.scene.entities.len(), roots + 1);
    let empty = h.state().doc.sel.active().cloned().expect("the new entity");
    assert_eq!(empty.len(), 1);
    assert_eq!(h.state().doc.scene.get(&empty).unwrap().name, "empty");
    click(&mut h, "GameObject");
    assert_eq!(
        h.query_all_by_label_contains("Create Empty").count(),
        2,
        "Create Empty and Create Empty Child"
    );
    click(&mut h, "Create Empty Child");
    egui::Popup::close_all(&h.ctx);
    h.run_steps(2);
    let child = h.state().doc.sel.active().cloned().unwrap();
    assert_eq!(child.len(), empty.len() + 1, "created under the selection");
    assert_eq!(&child[..empty.len()], &empty[..]);
    assert_eq!(h.state().doc.scene.entities.len(), roots + 1);

    // Move To View: the entity lands on the Scene view's pivot.
    let rock = find(&h.state().doc.scene, "rock-1");
    run(&mut h, Cmd::Select(Some(rock.clone())));
    h.state_mut()
        .scene_view
        .cam
        .look_from(Vec3::new(6.0, 5.0, -7.0), Vec3::new(2.0, 1.0, 3.0));
    h.run_steps(80);
    let cam = h.state().scene_view.cam;
    run(&mut h, Cmd::MoveToView);
    let at = crate::ops::world_position(&h.state().doc.scene, &rock).unwrap();
    let d = at - cam.target;
    assert!(d.dot(d) < 1e-6, "{at:?} vs {:?}", cam.target);

    // Align With View: where the eye is, facing where it looks.
    run(&mut h, Cmd::AlignWithView);
    let m = crate::ops::world_matrix(&h.state().doc.scene, &rock).unwrap();
    let at = m.transform_point(Vec3::ZERO);
    let d = at - cam.eye();
    assert!(d.dot(d) < 1e-6, "at the eye");
    let fwd = m.transform_point(Vec3::new(0.0, 0.0, 1.0)) - at;
    let look = cam.target - cam.eye();
    let cos = fwd.dot(look) / (fwd.dot(fwd).sqrt() * look.dot(look).sqrt());
    assert!(cos > 0.999, "its +Z along the view: cos {cos}");
    // One undo step each.
    run(&mut h, Cmd::Undo);
    run(&mut h, Cmd::Undo);

    // The game camera takes the view; Look Through goes back to it.
    run(&mut h, Cmd::CameraToView);
    let c = h.state().doc.scene.environment.camera;
    let eye = cam.eye();
    assert!((c.eye[0] - eye.x).abs() < 1e-4 && (c.eye[1] - eye.y).abs() < 1e-4);
    assert!((c.target[2] - cam.target.z).abs() < 1e-4);
    assert!(h.state().doc.dirty());
    h.state_mut()
        .scene_view
        .cam
        .look_from(Vec3::new(0.0, 30.0, 0.5), Vec3::ZERO);
    run(&mut h, Cmd::ViewToCamera);
    h.run_steps(40);
    let now = h.state().scene_view.cam.eye() - eye;
    assert!(now.dot(now) < 1e-3, "back at the game camera");

    // An asset in the Inspector, then nothing selected: the scene's
    // settings, by command, by Esc and by Shift+D.
    let material = h.state().lib.materials.keys().next().cloned().unwrap();
    for way in 0..3 {
        run(
            &mut h,
            Cmd::SelectAsset(AssetSel::Material(material.clone())),
        );
        assert!(h.state().asset_sel.is_some() && h.state().doc.sel.active().is_none());
        match way {
            0 => run(&mut h, Cmd::SceneSettings),
            1 => {
                h.key_press(egui::Key::Escape);
                h.run_steps(3);
            }
            _ => {
                h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::D);
                h.run_steps(3);
            }
        }
        assert!(h.state().asset_sel.is_none(), "way {way}");
    }

    // Help › Coming from Unity: the cheat sheet, clean at 960x600.
    click(&mut h, "Help");
    click(&mut h, "Coming from Unity");
    assert!(h.state().show_unity);
    crate::layout_audit::assert_clean(&mut h, size, true, "Unity cheat sheet");
    h.state_mut().show_unity = false;
    // The shortcuts list scrolls instead of leaving a small window.
    h.state_mut().show_shortcuts = true;
    h.run_steps(3);
    crate::layout_audit::assert_clean(&mut h, size, true, "shortcuts");
    h.state_mut().show_shortcuts = false;
    // Updates: a development checkout is reported on, never changed.
    h.state_mut().update.show = true;
    h.run_steps(3);
    assert!(h.query_by_label_contains("development checkout").is_some());
    assert!(h.query_by_label("Update").is_none());
    crate::layout_audit::assert_clean(&mut h, size, true, "updates window");
    h.state_mut().update.show = false;
    // Window › Layouts › Default puts a moved layout back.
    run(&mut h, Cmd::FocusTab(Tab::Net));
    run(&mut h, Cmd::ResetLayout);
    h.run_steps(3);
    crate::layout_audit::assert_clean(&mut h, size, true, "default layout");
    leave_temp_project(&repo);
}

/// The Scene view's Unity tools: a left drag on empty space box-selects
/// what its rectangle holds (Shift adds), Q is the View tool (a left drag
/// pans and never selects), W/E/R go back to the gizmo tools.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn scene_view_box_selects_and_the_view_tool_pans() {
    use egui::{Modifiers, PointerButton};
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    run(&mut h, Cmd::Select(None));
    let button = |h: &mut Harness<'static, App>, b: PointerButton, pos: egui::Pos2, down: bool| {
        h.event(egui::Event::PointerButton {
            pos,
            button: b,
            pressed: down,
            modifiers: h.input().modifiers,
        })
    };
    let drag = |h: &mut Harness<'static, App>, from: egui::Pos2, to: egui::Pos2| {
        h.hover_at(from);
        h.run_steps(1);
        button(h, PointerButton::Primary, from, true);
        for k in 1..=8 {
            h.hover_at(from + (to - from) * (k as f32 / 8.0));
            h.run_steps(1);
        }
        button(h, PointerButton::Primary, to, false);
        h.run_steps(3);
    };
    // A view of the rock from a little above it: the rock near the middle
    // of the picture, and nothing's origin in the sky at the top.
    let rock = find(&h.state().doc.scene, "rock-1");
    let at = crate::ops::world_position(&h.state().doc.scene, &rock).unwrap();
    h.state_mut().scene_view.cam.look_from(
        at + trino_core::Vec3::new(0.0, 2.0, -6.0),
        at + trino_core::Vec3::new(0.0, 0.4, 0.0),
    );
    h.run_steps(80);
    let widget = h.get_by_label("View orientation").rect().center();
    let (iw, ih) = h.state().scene_view.internal_size();
    let rect = egui::Rect::from_min_size(
        egui::pos2(widget.x + 48.0 - iw as f32, widget.y - 52.0),
        egui::vec2(iw as f32, ih as f32),
    );
    let cam = h.state().scene_view.cam.camera();
    let proj = crate::gizmo::Proj::new(&cam, (iw, ih), rect);
    let rock_at = proj.project(at).expect("in front of the camera");
    assert!(rect.shrink(60.0).contains(rock_at), "the rock is in view");
    // Where the plain boxes below go: a corner no entity's origin shows in.
    let far = rect.left_top() + egui::vec2(30.0, 60.0);
    let empty = egui::Rect::from_min_size(far, egui::vec2(8.0, 8.0)).expand(4.0);
    assert!(
        !h.state().resolved.items.iter().any(|i| proj
            .project(crate::gizmo::translation(&i.matrix))
            .is_some_and(|p| empty.contains(p))),
        "the test's empty corner holds an entity"
    );

    // A box around the rock's origin, started on empty ground beside it.
    let pad = egui::vec2(34.0, 34.0);
    drag(&mut h, rock_at - pad, rock_at + pad);
    let picked = h.state().doc.selection();
    assert!(picked.contains(&rock), "the box holds the rock: {picked:?}");
    let first = picked.len();

    // A plain box elsewhere replaces the selection; Shift adds to it.
    drag(&mut h, far, far + egui::vec2(8.0, 8.0));
    assert!(
        h.state().doc.selection().is_empty(),
        "an empty box deselects"
    );
    drag(&mut h, rock_at - pad, rock_at + pad);
    assert_eq!(h.state().doc.selection().len(), first);
    h.input_mut().modifiers = Modifiers::SHIFT;
    drag(&mut h, far, far + egui::vec2(8.0, 8.0));
    h.input_mut().modifiers = Modifiers::NONE;
    assert_eq!(
        h.state().doc.selection().len(),
        first,
        "Shift keeps what was selected"
    );

    // Q: the View tool. A left drag pans, and neither selects nor moves
    // an entity.
    h.hover_at(rect.center());
    h.run_steps(1);
    h.key_press(egui::Key::Q);
    h.run_steps(2);
    assert!(h.state().scene_view.hand);
    let before = (h.state().scene_view.cam, h.state().doc.selection());
    let rock_pos = h.state().doc.scene.get(&rock).unwrap().transform.pos;
    drag(&mut h, rock_at, rock_at + egui::vec2(90.0, 30.0));
    let cam = h.state().scene_view.cam;
    let moved = cam.target - before.0.target;
    assert!(moved.dot(moved) > 1e-4, "the View tool pans");
    assert!((cam.yaw - before.0.yaw).abs() < 1e-6 && (cam.dist - before.0.dist).abs() < 1e-6);
    assert_eq!(h.state().doc.selection(), before.1, "and selects nothing");
    assert_eq!(
        h.state().doc.scene.get(&rock).unwrap().transform.pos,
        rock_pos
    );
    // W: back to the Move tool.
    h.hover_at(rect.center());
    h.run_steps(1);
    h.key_press(egui::Key::W);
    h.run_steps(2);
    assert!(!h.state().scene_view.hand);
    assert!(
        !h.state().scene_view.grabbing(),
        "no pointer lock outside a flight"
    );
    leave_temp_project(&repo);
}

// ------------------------------------------------- the Unity guide's media --

/// What a recorded clip draws over the editor: the pointer (a headless
/// window has none) and what the hands are doing.
#[derive(Clone, Default)]
pub struct Demo {
    pub pointer: Option<egui::Pos2>,
    pub caption: String,
}

/// Draw `demo` over everything (called by the app while a clip records).
pub fn draw_demo(ctx: &egui::Context, demo: &Demo) {
    use crate::theme::{self, c};
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Debug,
        egui::Id::new("trino-demo"),
    ));
    let screen = ctx.content_rect();
    if !demo.caption.is_empty() {
        let font = egui::FontId::new(19.0, theme::bold());
        let galley = painter.layout_no_wrap(demo.caption.clone(), font, egui::Color32::WHITE);
        let size = galley.size() + egui::vec2(28.0, 16.0);
        let rect = egui::Rect::from_center_size(
            egui::pos2(screen.center().x, screen.bottom() - 54.0),
            size,
        );
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(10),
            egui::Color32::from_black_alpha(215),
        );
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(10),
            egui::Stroke::new(1.5, c::ACCENT),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            rect.min + egui::vec2(14.0, 8.0),
            galley,
            egui::Color32::WHITE,
        );
    }
    if let Some(p) = demo.pointer {
        // An arrow pointer, tip at `p`.
        let pts: Vec<egui::Pos2> = [
            (0.0, 0.0),
            (0.0, 17.0),
            (4.5, 13.0),
            (7.5, 20.0),
            (10.0, 19.0),
            (7.0, 12.0),
            (12.5, 12.0),
        ]
        .iter()
        .map(|(x, y)| p + egui::vec2(*x, *y))
        .collect();
        painter.add(egui::Shape::convex_polygon(
            pts[..3].to_vec(),
            egui::Color32::WHITE,
            egui::Stroke::NONE,
        ));
        painter.add(egui::Shape::convex_polygon(
            vec![pts[2], pts[3], pts[4], pts[5]],
            egui::Color32::WHITE,
            egui::Stroke::NONE,
        ));
        painter.add(egui::Shape::convex_polygon(
            vec![pts[0], pts[2], pts[5], pts[6]],
            egui::Color32::WHITE,
            egui::Stroke::NONE,
        ));
        painter.add(egui::Shape::closed_line(
            pts,
            egui::Stroke::new(1.2, egui::Color32::BLACK),
        ));
    }
}

/// The window as a PNG at `path`.
fn write_png<S>(path: &Path, h: &mut Harness<'static, S>) {
    let img = h.render().expect("a rendered frame");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(img.as_raw())
        .unwrap();
}

/// A clip being recorded: every third frame of the editor (20 a second of
/// its own time) as a numbered PNG.
struct Clip {
    dir: PathBuf,
    steps: usize,
    written: usize,
}

impl Clip {
    const EVERY: usize = 3;

    fn new(out: &Path, name: &str) -> Self {
        let dir = out.join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Clip {
            dir,
            steps: 0,
            written: 0,
        }
    }

    /// One frame of the editor.
    fn step(&mut self, h: &mut Harness<'static, App>) {
        h.step();
        if self.steps.is_multiple_of(Self::EVERY) {
            write_png(&self.dir.join(format!("f{:04}.png", self.written)), h);
            self.written += 1;
        }
        self.steps += 1;
    }

    fn hold(&mut self, h: &mut Harness<'static, App>, frames: usize) {
        for _ in 0..frames {
            self.step(h);
        }
    }

    fn caption(&mut self, h: &mut Harness<'static, App>, text: &str) {
        h.state_mut().demo.get_or_insert_default().caption = text.into();
    }

    /// The pointer glides to `to` (eased), the editor seeing every move.
    fn glide(&mut self, h: &mut Harness<'static, App>, to: egui::Pos2, frames: usize) {
        let from = h
            .state()
            .demo
            .as_ref()
            .and_then(|d| d.pointer)
            .unwrap_or(to);
        for k in 1..=frames {
            let t = k as f32 / frames as f32;
            let t = t * t * (3.0 - 2.0 * t);
            let p = from + (to - from) * t;
            h.hover_at(p);
            h.state_mut().demo.get_or_insert_default().pointer = Some(p);
            self.step(h);
        }
    }

    fn button(&mut self, h: &mut Harness<'static, App>, button: egui::PointerButton, down: bool) {
        let pos = h.state().demo.as_ref().and_then(|d| d.pointer).unwrap();
        h.event(egui::Event::PointerButton {
            pos,
            button,
            pressed: down,
            modifiers: h.input().modifiers,
        });
        self.step(h);
    }

    /// Press at the pointer, glide to `to`, release.
    fn drag(
        &mut self,
        h: &mut Harness<'static, App>,
        button: egui::PointerButton,
        to: egui::Pos2,
        frames: usize,
    ) {
        self.button(h, button, true);
        self.glide(h, to, frames);
        self.button(h, button, false);
    }
}

/// The Scene view's picture on screen and its projection.
pub(crate) fn scene_proj(h: &Harness<'static, App>) -> crate::gizmo::Proj {
    let widget = h.get_by_label("View orientation").rect().center();
    let (iw, ih) = h.state().scene_view.internal_size();
    let rect = egui::Rect::from_min_size(
        egui::pos2(widget.x + 48.0 - iw as f32, widget.y - 52.0),
        egui::vec2(iw as f32, ih as f32),
    );
    let cam = h.state().scene_view.cam.camera();
    crate::gizmo::Proj::new(&cam, (iw, ih), rect)
}

/// The pictures and clips of `docs/unity/README.md`, written under
/// `$TRINO_UNITY_MEDIA` (nothing without it): stills as PNGs, each clip as
/// a folder of frames that `docs/unity/media/make.sh` turns into a GIF and
/// an MP4. Everything shown is driven through the editor's own input, as
/// the tests above do.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn unity_guide_media() {
    use egui::{Key, Modifiers, PointerButton};
    use trino_core::Vec3;
    let Some(out) = std::env::var_os("TRINO_UNITY_MEDIA").map(PathBuf::from) else {
        return;
    };
    let out = std::path::absolute(&out).unwrap();
    let still = |h: &mut Harness<'static, App>, name: &str| {
        h.run_steps(6);
        write_png(&out.join(name), h);
    };

    // ---- the launcher, with a few sample projects in its recent list ----
    {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects");
        std::fs::create_dir_all(&base).unwrap();
        let games = tempfile::Builder::new()
            .prefix("games-")
            .tempdir_in(base.canonicalize().unwrap())
            .unwrap();
        let recent = games.path().join("recent-projects.txt");
        let now = crate::recent::now();
        let mut lines = String::new();
        for (name, age) in [
            ("kart-racer", 20 * 60),
            ("castle-quest", 26 * 3600),
            ("football-manager", 6 * 86_400),
        ] {
            let dir = games.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("trino.toml"),
                format!("[project]\nname = \"{name}\"\n"),
            )
            .unwrap();
            lines += &format!("{}\t{}\n", now - age, dir.display());
        }
        std::fs::write(&recent, lines).unwrap();
        // SAFETY: --ignored --test-threads=1 only (module docs).
        unsafe {
            std::env::set_var("TRINO_EDITOR_RECENT", &recent);
            std::env::remove_var("TRINO_EDITOR_SCENE");
        }
        let built = std::panic::catch_unwind(|| {
            Harness::builder()
                .with_size(egui::vec2(1280.0, 720.0))
                .wgpu()
                .build_eframe(|cc| crate::Shell::new(cc, &crate::Start::Launcher))
        });
        // SAFETY: as above.
        unsafe { std::env::remove_var("TRINO_EDITOR_RECENT") };
        let Ok(mut l) = built else {
            eprintln!("skipping the guide's media (no GPU adapter)");
            return;
        };
        // (A neutral folder: the picture is published, this machine's
        // home directory is not.)
        match &mut l.state_mut().screen {
            crate::Screen::Launcher(launcher) => launcher.folder = "/home/you/games".into(),
            _ => unreachable!("the launcher was asked for"),
        }
        l.run_steps(6);
        write_png(&out.join("launcher.png"), &mut l);
    }

    // ---- stills, at the default window size ----
    let Some((mut h, tmp, repo)) = temp_project_app(egui::vec2(1600.0, 940.0)) else {
        return;
    };
    let robot = find(&h.state().doc.scene, "robot-walker");
    run(&mut h, Cmd::Select(Some(robot.clone())));
    h.run_steps(60);
    still(&mut h, "editor-overview.png");
    run(
        &mut h,
        Cmd::SelectAsset(AssetSel::Material("materials/water".into())),
    );
    still(&mut h, "material.png");
    run(&mut h, Cmd::Select(Some(robot.clone())));
    h.state_mut().anim.model = Some("models/strider".into());
    h.state_mut().anim.mode = crate::anim_panel::AnimMode::Graph;
    run(&mut h, Cmd::FocusTab(Tab::Animation));
    wait_for(&mut h, "the animation graph", |a| a.anim.graph.is_some());
    h.run_steps(30);
    still(&mut h, "animation.png");
    run(&mut h, Cmd::FocusTab(Tab::Scene));
    h.state_mut().show_unity = true;
    still(&mut h, "cheat-sheet.png");
    h.state_mut().show_unity = false;
    drop(h);
    leave_temp_project(&repo);
    drop(tmp);

    // ---- clips, at 1280x720 ----
    // (A step is 1/60 s here: the camera flies and eases as a person sees.)
    let size = egui::vec2(1280.0, 720.0);
    let Some((mut h, tmp, repo)) = temp_project_app_timed(size, 1.0 / 60.0, |repo, p| {
        // A second scene to open.
        std::fs::copy(
            repo.join("scenes/striders.scene.ron"),
            p.join("scenes/striders.scene.ron"),
        )
        .unwrap();
    }) else {
        return;
    };
    run(&mut h, Cmd::Select(None));
    h.run_steps(60);
    let view = scene_proj(&h).rect;
    let mid = view.center();
    h.state_mut().demo = Some(Demo {
        pointer: Some(mid),
        caption: String::new(),
    });

    // 1. Navigation.
    let mut clip = Clip::new(&out, "navigation");
    clip.caption(&mut h, "Alt + left drag: orbit");
    clip.hold(&mut h, 20);
    h.input_mut().modifiers = Modifiers::ALT;
    clip.button(&mut h, PointerButton::Primary, true);
    clip.glide(&mut h, mid + egui::vec2(230.0, 0.0), 50);
    clip.glide(&mut h, mid + egui::vec2(150.0, 70.0), 30);
    clip.button(&mut h, PointerButton::Primary, false);
    h.input_mut().modifiers = Modifiers::NONE;
    clip.hold(&mut h, 12);

    clip.caption(&mut h, "Middle drag: pan");
    clip.glide(&mut h, mid, 18);
    clip.drag(
        &mut h,
        PointerButton::Middle,
        mid + egui::vec2(-170.0, 50.0),
        45,
    );
    clip.hold(&mut h, 12);

    clip.caption(&mut h, "Wheel (or Alt + right drag): zoom");
    clip.glide(&mut h, mid, 18);
    for delta in [60.0, 60.0, 60.0, 60.0, -60.0, -60.0] {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, delta),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        clip.hold(&mut h, 9);
    }
    clip.hold(&mut h, 12);

    clip.caption(&mut h, "Hold right button + W A S D: fly (Shift: faster)");
    clip.button(&mut h, PointerButton::Secondary, true);
    // Look up a little first (the view looks down at the scene, and
    // flying along it would end in the floor), then forward and aside.
    let level = (h.state().scene_view.cam.pitch - 0.32).max(0.0) / crate::gizmo::ORBIT_PER_PX;
    clip.glide(&mut h, mid + egui::vec2(0.0, -level), 30);
    h.key_down(Key::W);
    clip.glide(&mut h, mid + egui::vec2(70.0, -level), 66);
    h.key_up(Key::W);
    h.key_down(Key::D);
    clip.glide(&mut h, mid + egui::vec2(20.0, -level + 10.0), 54);
    h.key_up(Key::D);
    clip.hold(&mut h, 10);
    clip.button(&mut h, PointerButton::Secondary, false);
    clip.hold(&mut h, 12);

    clip.caption(&mut h, "F: frame the selection");
    let robot = find(&h.state().doc.scene, "robot-walker");
    run(&mut h, Cmd::Select(Some(robot)));
    clip.hold(&mut h, 15);
    h.hover_at(mid);
    h.key_press(Key::F);
    clip.hold(&mut h, 60);
    drop(clip);

    // 2. Tools.
    let mut clip = Clip::new(&out, "tools");
    run(&mut h, Cmd::Select(None));
    let crates = find(&h.state().doc.scene, "crate-a");
    let at = crate::ops::world_position(&h.state().doc.scene, &crates).unwrap();
    h.state_mut().scene_view.cam.look_from(
        at + Vec3::new(3.5, 3.5, -5.5),
        at + Vec3::new(0.0, 0.3, 0.0),
    );
    h.run_steps(90);
    let proj = scene_proj(&h);
    let on = proj.project(at + Vec3::new(0.0, 0.3, 0.0)).unwrap();
    clip.caption(&mut h, "Click: select");
    clip.glide(&mut h, on, 30);
    clip.button(&mut h, PointerButton::Primary, true);
    clip.button(&mut h, PointerButton::Primary, false);
    clip.hold(&mut h, 25);

    clip.caption(&mut h, "W: Move tool (hold Ctrl to snap)");
    h.key_press(Key::W);
    let sel = h
        .state()
        .doc
        .sel
        .active()
        .cloned()
        .expect("the click selected");
    let origin = crate::ops::world_position(&h.state().doc.scene, &sel).unwrap();
    let g = crate::tools::gizmo::Gizmo::new(&proj, origin, crate::tools::group::Frame::WORLD);
    let handle = proj
        .project(origin + Vec3::new(g.len * 0.85, 0.0, 0.0))
        .unwrap();
    clip.glide(&mut h, handle, 25);
    let along = (handle - proj.project(origin).unwrap()).normalized();
    clip.drag(&mut h, PointerButton::Primary, handle + along * 120.0, 45);
    clip.hold(&mut h, 15);

    clip.caption(&mut h, "E: Rotate tool    R: Scale tool");
    h.key_press(Key::E);
    clip.hold(&mut h, 30);
    h.key_press(Key::R);
    clip.hold(&mut h, 30);
    h.key_press(Key::W);

    clip.caption(&mut h, "Ctrl+D: duplicate");
    h.key_press_modifiers(Modifiers::COMMAND, Key::D);
    clip.hold(&mut h, 35);

    clip.caption(&mut h, "Left drag on empty space: box select");
    let proj = scene_proj(&h);
    let from = proj.rect.left_top() + egui::vec2(90.0, 110.0);
    clip.glide(&mut h, from, 30);
    clip.drag(
        &mut h,
        PointerButton::Primary,
        proj.rect.right_bottom() - egui::vec2(140.0, 110.0),
        55,
    );
    clip.hold(&mut h, 45);
    drop(clip);

    // 3. Scenes.
    let mut clip = Clip::new(&out, "scenes");
    run(&mut h, Cmd::Select(None));
    clip.caption(&mut h, "Ctrl+O: Open Scene");
    clip.hold(&mut h, 15);
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    clip.hold(&mut h, 40);
    clip.caption(&mut h, "Type to filter, Enter to open");
    for n in 1..="strid".len() {
        if let Some(p) = h.state_mut().scene_picker.as_mut() {
            p.filter = "strid"[..n].into();
        }
        clip.hold(&mut h, 8);
    }
    clip.hold(&mut h, 20);
    h.key_press(Key::Enter);
    clip.caption(&mut h, "Each open scene is a tab");
    clip.hold(&mut h, 70);
    clip.caption(&mut h, "Ctrl+Shift+S: Save As (a scene is a text file)");
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    clip.hold(&mut h, 60);
    h.state_mut().dialog = None;
    clip.caption(&mut h, "Edit > Scene Settings: camera, light, fog");
    run(&mut h, Cmd::SceneSettings);
    clip.hold(&mut h, 60);
    drop(clip);

    h.state_mut().demo = None;
    drop(h);
    leave_temp_project(&repo);
    drop(tmp);
}

/// A project with a game of its own (a desktop crate, here with the game
/// beside a tool): Play runs the game, naming its binary; the Game view
/// starts on the project's platform, and Play passes that look on; the
/// Console gets what cargo and the game print; the toolbar says building,
/// then running; a build that fails says why. The engine's platformer
/// Level tab is not offered where its level file is not.
#[cfg(unix)]
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_runs_the_projects_game_and_says_how_it_went() {
    use std::os::unix::fs::PermissionsExt;
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, tmp, repo)) = temp_project_app_with(size, |_, p| {
        std::fs::remove_dir_all(p.join("examples")).unwrap();
        let write = |rel: &str, text: &str| {
            let path = p.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "trino.toml",
            "[project]\nname = \"kart\"\nplatforms = [\"pc\", \"web\"]\n",
        );
        write("Cargo.toml", "[workspace]\nmembers = [\"pc\"]\n");
        write(
            "pc/Cargo.toml",
            "[package]\nname = \"kart-pc\"\n\
             [[bin]]\nname = \"kart\"\npath = \"src/main.rs\"\n\
             [[bin]]\nname = \"kart-shots\"\npath = \"src/bin/shots.rs\"\n",
        );
        write("pc/src/main.rs", "fn main() {}\n");
        write("pc/src/bin/shots.rs", "fn main() {}\n");
        // cargo, played by a script: it notes how it was called, builds
        // (or fails to, when `fail` exists), then "runs the game".
        write(
            "fake-cargo.sh",
            "#!/bin/sh\n\
             echo \"$@\" > cargo-args.txt\n\
             echo \"sim=$TRINO_SIM scene=$TRINO_SCENE\" >> cargo-args.txt\n\
             echo '   Compiling kart-pc v0.1.0' >&2\n\
             if [ -f fail ]; then\n\
             \x20 echo 'error: could not compile `kart-pc` (bin \"kart\")' >&2\n\
             \x20 exit 101\n\
             fi\n\
             echo '     Running `target/debug/kart`' >&2\n\
             echo 'TRINO_HELLO from the game'\n\
             exec sleep 600\n",
        );
        std::fs::set_permissions(
            p.join("fake-cargo.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }) else {
        return;
    };
    let cargo = std::env::var_os("CARGO");
    // SAFETY: --ignored --test-threads=1 only (module docs).
    unsafe { std::env::set_var("CARGO", tmp.path().join("fake-cargo.sh")) };
    let said = |h: &Harness<'static, App>, text: &str| {
        h.state().log.entries.iter().any(|e| e.text.contains(text))
    };
    let called = |tmp: &Path| std::fs::read_to_string(tmp.join("cargo-args.txt")).unwrap();

    {
        let app = h.state();
        assert!(app.has_game, "a desktop crate in the workspace");
        assert!(!app.play_runs_scene(), "Play runs the game");
        assert_eq!(
            app.game_view.profile,
            trino_platform_pc::SimProfile::Native,
            "a PC and Web project previews the PC, not the N64"
        );
        assert!(!Tab::Level.offered() && !app.has_tab(Tab::Level));
        assert!(app.has_tab(Tab::Scene) && app.has_tab(Tab::Animation));
    }

    // Play: the game's binary by name, with the look the Game view shows.
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play.as_ref().is_some_and(|p| p.label == "kart"));
    wait_for(&mut h, "the game to run", |a| {
        a.play.as_ref().is_some_and(|p| !p.building)
    });
    assert_eq!(
        called(tmp.path()),
        "run -p kart-pc --bin kart\nsim=native scene=\n"
    );
    wait_for(&mut h, "the game's output", |a| {
        a.log
            .entries
            .iter()
            .any(|e| e.text.contains("TRINO_HELLO from the game"))
    });
    assert!(said(&h, "Compiling kart-pc"), "the build shows too");
    assert!(h.query_by_label_contains("running").is_some());
    crate::layout_audit::assert_clean(&mut h, size, true, "the game running");
    // Stop ends it.
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play.is_none());
    assert!(said(&h, "kart stopped"));
    assert_eq!(errors(&h), 0);

    // A build that fails: the reason, not a silent "started".
    std::fs::write(tmp.path().join("fail"), "").unwrap();
    run(&mut h, Cmd::TogglePlay);
    wait_for(&mut h, "the failed build", |a| a.play.is_none());
    assert!(
        h.state().log.entries.iter().any(|e| {
            e.level == crate::log::Level::Error
                && e.text.contains("kart did not run")
                && e.text.contains("could not compile `kart-pc`")
        }),
        "the toast says why"
    );
    std::fs::remove_file(tmp.path().join("fail")).unwrap();

    // The scene player is one pick away, and the button then repeats it.
    h.state_mut().play_choice.mode = Some(crate::play_game::PlayMode::Scene);
    assert!(h.state().play_runs_scene());
    run(&mut h, Cmd::TogglePlay);
    wait_for(&mut h, "the scene player", |a| {
        a.play.as_ref().is_some_and(|p| !p.building)
    });
    let call = called(tmp.path());
    assert!(
        call.starts_with("run --manifest-path ") && call.contains("-p trino-app-pc\n"),
        "{call}"
    );
    assert!(
        call.ends_with("scene=scenes/showcase.scene.ron\n"),
        "{call}"
    );
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play.is_none());

    // SAFETY: as above.
    unsafe {
        match cargo {
            Some(c) => std::env::set_var("CARGO", c),
            None => std::env::remove_var("CARGO"),
        }
    }
    leave_temp_project(&repo);
}

/// A scene kept outside `scenes/` (a game's `docs/`) is in Open Scene's
/// list after the project's own, opens in a tab, follows its file like any
/// other, and is never what a project opens by itself. A project whose
/// only scenes are elsewhere says so in the empty Hierarchy.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn scenes_outside_the_scenes_folder_are_found_opened_and_followed() {
    let size = egui::vec2(1600.0, 1000.0);
    let extra = PathBuf::from("docs/shots/evidence.scene.ron");
    let Some((mut h, tmp, repo)) = temp_project_app_with(size, |_, p| {
        scene_copy(p, "docs/shots/evidence.scene.ron", "evidence");
        // Not the project's: a build tree's copy.
        scene_copy(p, "target/old/scenes/stale.scene.ron", "stale");
    }) else {
        return;
    };
    run(&mut h, Cmd::PickScene);
    {
        let pick = h.state().scene_picker.as_ref().expect("the picker shows");
        assert_eq!(
            pick.scenes.last(),
            Some(&extra),
            "after the ones in scenes/"
        );
        assert!(pick.scenes[0].starts_with("scenes"));
        assert!(!pick.scenes.iter().any(|s| s.starts_with("target")));
    }
    h.state_mut().scene_picker = None;
    run(&mut h, Cmd::OpenScene(extra.clone()));
    assert_eq!(h.state().doc.path, extra);
    assert_eq!(h.state().doc.scene.name, "evidence");
    assert_eq!(h.state().open_docs.len(), 1, "the showcase keeps its tab");
    // An outside edit to it (an agent, a text editor) shows up.
    h.run_steps(4);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let file = tmp.path().join(&extra);
    let mut scene = trino_scene::Scene::from_ron(&std::fs::read_to_string(&file).unwrap()).unwrap();
    scene.entities.truncate(1);
    scene.entities[0].name = "renamed-outside".into();
    std::fs::write(&file, scene.to_ron()).unwrap();
    wait_for(&mut h, "the outside edit", |a| {
        a.doc
            .scene
            .entities
            .first()
            .is_some_and(|e| e.name == "renamed-outside")
    });
    assert_eq!(h.state().doc.scene.entities.len(), 1);
    assert_eq!(errors(&h), 0);

    // Emptied: the Hierarchy offers the project's other scenes.
    h.state_mut().doc.scene.entities.clear();
    h.run_steps(4);
    assert!(h.query_by_label_contains("Open Scene... (").is_some());
    crate::layout_audit::assert_clean(&mut h, size, true, "an empty scene's Hierarchy");
    leave_temp_project(&repo);
}

/// A project with many scenes open at once (a game's two dozen evidence
/// scenes): the toolbar shows the tabs it has room for and keeps the rest
/// in a menu, at the editor's smallest window too. Nothing leaves the
/// window, and every scene stays one click away.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn many_open_scenes_stay_inside_the_toolbar() {
    const SCENES: usize = 16;
    let rel = |i: usize| PathBuf::from(format!("scenes/many/cena_deserto_neve_{i:02}.scene.ron"));
    for size in [egui::vec2(1600.0, 1000.0), egui::vec2(960.0, 600.0)] {
        let Some((mut h, _tmp, repo)) = temp_project_app_with(size, |_, p| {
            for i in 0..SCENES {
                scene_copy(
                    p,
                    &rel(i).to_string_lossy(),
                    &format!("cena_deserto_neve_{i:02}"),
                );
            }
        }) else {
            return;
        };
        for i in 0..SCENES {
            run(&mut h, Cmd::OpenScene(rel(i)));
        }
        assert_eq!(h.state().open_docs.len(), SCENES, "a tab each");
        assert_eq!(h.state().doc.path, rel(SCENES - 1));
        crate::layout_audit::assert_clean(&mut h, size, true, "sixteen scenes open");
        // The ones without room wait in the menu, by name. (The toasts of
        // sixteen opens would cover its lower rows at the smallest window.)
        h.state_mut().log.dismiss_toasts();
        h.run_steps(2);
        click(&mut h, " more");
        crate::layout_audit::assert_clean(&mut h, size, true, "the other scenes' menu");
        // The scene opened just before the one in front is the last in the
        // list.
        let pick = SCENES - 2;
        click(
            &mut h,
            &format!(
                "{} cena_deserto_neve_{pick:02}",
                crate::theme::icon::CUBE_TRANSPARENT
            ),
        );
        h.run_steps(4);
        assert_eq!(h.state().doc.path, rel(pick), "switched from the menu");
        assert_eq!(h.state().open_docs.len(), SCENES);
        // Closing them all leaves a clean bar.
        while !h.state().open_docs.is_empty() {
            run(&mut h, Cmd::CloseScene(0));
        }
        crate::layout_audit::assert_clean(&mut h, size, true, "one scene left");
        assert_eq!(errors(&h), 0);
        leave_temp_project(&repo);
    }
}

/// Step until the editor puts text on the clipboard (a frame's output).
fn copied(h: &mut Harness<'static, App>) -> Option<String> {
    for _ in 0..6 {
        h.step();
        for c in &h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                return Some(t.clone());
            }
        }
    }
    None
}

fn entity_count(h: &Harness<'static, App>) -> usize {
    let mut n = 0;
    h.state().doc.scene.walk(|_, _| n += 1);
    n
}

/// A real keyboard's Ctrl+C, Ctrl+X and Ctrl+V never reach the editor as
/// keys: the window layer (egui-winit) hands them over as Copy, Cut and
/// Paste events. The scene's shortcuts read those events (they used to
/// match the keys only, which a test can send and a keyboard can't, so
/// copy and paste did nothing for a person), and leave them alone while a
/// text field or a dialog has the keyboard.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn clipboard_events_copy_cut_and_paste_entities() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    let walker = find(&h.state().doc.scene, "robot-walker");
    run(&mut h, Cmd::Select(Some(walker.clone())));
    let before = entity_count(&h);

    // Copy: the entity's RON is on the clipboard, the scene is untouched.
    h.event(egui::Event::Copy);
    let text = copied(&mut h).expect("the Copy event copies the selection");
    let entity: trino_scene::Entity = ron::from_str(&text).expect("an entity as RON");
    assert_eq!(entity.name, "robot-walker");
    assert_eq!(entity_count(&h), before);
    assert!(!h.state().doc.dirty(), "a copy edits nothing");

    // Paste: what the keyboard's Ctrl+V delivers, with no menu click before.
    h.event(egui::Event::Paste(text.clone()));
    h.run_steps(4);
    assert_eq!(entity_count(&h), before + 1, "the Paste event pastes");
    assert!(h.state().doc.dirty());
    // Once: the event is not read again by a later frame.
    h.run_steps(4);
    assert_eq!(entity_count(&h), before + 1);

    // Cut: copied, then deleted; undo brings it back.
    let pasted = h
        .state()
        .doc
        .sel
        .active()
        .cloned()
        .expect("the paste is selected");
    assert_ne!(pasted, walker, "the paste is a new entity");
    h.event(egui::Event::Cut);
    let cut = copied(&mut h).expect("the Cut event copies the selection");
    h.run_steps(3);
    assert!(ron::from_str::<trino_scene::Entity>(&cut).is_ok());
    assert_eq!(entity_count(&h), before, "and deletes it");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    assert_eq!(entity_count(&h), before + 1, "undo");

    // Text that is no entity: said, nothing created.
    let (warns, _) = h.state().log.counts();
    h.event(egui::Event::Paste("just some words".into()));
    h.run_steps(3);
    assert_eq!(entity_count(&h), before + 1);
    assert_eq!(h.state().log.counts().0, warns + 1, "a warning says so");

    // While the command palette has the keyboard, a paste is its text.
    run(&mut h, Cmd::Select(Some(walker.clone())));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    assert!(h.state().palette.is_some(), "Ctrl+K opens the palette");
    let n = entity_count(&h);
    h.event(egui::Event::Paste(text.clone()));
    h.run_steps(3);
    assert_eq!(entity_count(&h), n, "a paste into a text field");
    h.event(egui::Event::Copy);
    assert!(
        copied(&mut h).is_none_or(|t| ron::from_str::<trino_scene::Entity>(&t).is_err()),
        "a copy there is not the entity's"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().palette.is_none());

    // Edit › Cut does what the keys do.
    run(&mut h, Cmd::Select(Some(walker.clone())));
    let n = entity_count(&h);
    click(&mut h, "Edit");
    click(&mut h, "Cut");
    h.run_steps(3);
    assert_eq!(entity_count(&h), n - 1, "Edit › Cut");
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}

/// Esc closes the shortcut list (F1) before it reaches the selection; a
/// model dropped left of the origin is placed at 0, never at -0.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn escape_closes_the_shortcut_list_first() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    let walker = find(&h.state().doc.scene, "robot-walker");
    run(&mut h, Cmd::Select(Some(walker.clone())));
    h.key_press(egui::Key::F1);
    h.run_steps(3);
    assert!(h.state().show_shortcuts);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!h.state().show_shortcuts, "Esc closes the list");
    assert_eq!(
        h.state().doc.sel.active(),
        Some(&walker),
        "and the selection stays"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(
        h.state().doc.sel.active().is_none(),
        "the next Esc deselects"
    );
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}

/// Opening a project bakes only when something the bake reads changed
/// since the last one (a real project's bake is a minute; it ran on every
/// start). Assets › Reimport All bakes whatever the stamp says.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_second_opening_keeps_the_baked_assets_and_reimport_all_bakes() {
    let Some((h, tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    // ("baked N asset(s)" is the bake's own line.)
    let said = |h: &Harness<'static, App>, what: &str| {
        h.state()
            .log
            .entries
            .iter()
            .any(|e| e.text.starts_with(what))
    };
    let log: Vec<&str> = (h.state().log.entries.iter().take(8))
        .map(|e| e.text.as_str())
        .collect();
    assert!(said(&h, "baked "), "the first opening bakes: {log:?}");
    assert!(!said(&h, "assets are up to date"));
    let models = h.state().project.models.len();
    let sprites = h.state().project.sprites.len();
    assert!(models > 0 && sprites > 0);
    drop(h);

    // The same project again: nothing changed, nothing is baked, and the
    // same assets are loaded.
    let open = || {
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .wgpu()
            .build_eframe(|cc| App::new(cc));
        h.run_steps(4);
        h
    };
    let mut h = open();
    assert!(said(&h, "assets are up to date"), "the second opening");
    assert!(!said(&h, "baked "));
    assert_eq!(h.state().project.models.len(), models);
    assert_eq!(h.state().project.sprites.len(), sprites);
    assert_eq!(errors(&h), 0);

    // Reimport All bakes everything again.
    // (The menu, not the Assets tab of the same name: the topmost one.)
    let menu = h
        .query_all_by_label("Assets")
        .min_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .expect("the Assets menu");
    menu.click();
    h.run_steps(3);
    click(&mut h, "Reimport All");
    h.run_steps(3);
    assert!(said(&h, "baked "), "Reimport All bakes");
    assert_eq!(h.state().project.models.len(), models);
    assert_eq!(errors(&h), 0);
    drop(h);

    // A master edited while the editor was closed: the next opening bakes.
    let manifest = tmp.path().join("assets/manifest.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, format!("{text}\n# edited outside\n")).unwrap();
    let mut h = open();
    assert!(said(&h, "baked "), "a changed input bakes again");
    assert_eq!(errors(&h), 0);

    // A Reimport All whose bake fails says so (it said "reimported", in
    // green, over a Console full of the bake's error).
    let broken = format!("{text}\n[sprites.no-such]\nfile = \"sprites/no-such.png\"\n");
    std::fs::write(&manifest, broken).unwrap();
    let count = |h: &Harness<'static, App>, what: &str| {
        let log = &h.state().log;
        log.entries.iter().filter(|e| e.text.contains(what)).count()
    };
    let ok_before = count(&h, "reimported every asset");
    assert_eq!(count(&h, "the bake failed"), 0);
    run(&mut h, Cmd::ReimportAll);
    assert_eq!(count(&h, "the bake failed"), 1, "the failure is said");
    assert_eq!(count(&h, "reimported every asset"), ok_before);
    leave_temp_project(&repo);
}

/// Unity opens a prefab when it is double-clicked in the Project window.
/// (Here it used to add one more instance to the scene, as for a model, so
/// a person looking for the way into a prefab edited the scene instead.)
/// A model's double-click still adds it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn double_clicking_a_prefab_opens_it() {
    // (Frames of 1/60 s: two clicks a quarter of a second apart each, the
    // default step, are not a double click.)
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_timed(size, 1.0 / 60.0, |_, _| {}) else {
        return;
    };
    // On the tile's picture, above its name.
    let double_click = |h: &mut Harness<'static, App>, name: egui::Rect| {
        let at = name.center() - egui::vec2(0.0, 40.0);
        h.event(egui::Event::PointerMoved(at));
        h.run_steps(3);
        for pressed in [true, false, true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(2);
        }
        h.run_steps(6);
    };
    let before = entity_count(&h);
    h.state_mut().assets_tab = crate::panels::assets::AssetTab::Prefabs;
    // (The kits' prefabs come before it, a screen of them.)
    h.state_mut().assets_filter = "tree".into();
    h.run_steps(3);
    // (A search typed in the scene's Hierarchy must not follow into the
    // prefab: "tree" would hide the prefab's own parts.)
    h.state_mut().hierarchy_filter = "tree".into();
    h.run_steps(3);
    assert!(h.query_by_label("trunk").is_none());
    let tree = crate::ui_tests::assets_label(&h, "tree");
    double_click(&mut h, tree);
    assert!(h.state().doc.is_prefab(), "the prefab is open");
    assert_eq!(h.state().doc.path, Path::new("prefabs/tree.prefab.ron"));
    assert_eq!(h.state().hierarchy_filter, "", "the search was the scene's");
    h.get_by_label("trunk");
    h.get_by_label("leaves");
    run(&mut h, Cmd::ExitPrefab);
    assert!(!h.state().doc.is_prefab());
    assert_eq!(
        entity_count(&h),
        before,
        "and the scene has no new instance"
    );
    assert!(!h.state().doc.dirty());

    // A model: added to the scene, as before.
    // (A second apart from the clicks above, or these count as a third
    // and a fourth click of the same series.)
    h.state_mut().assets_tab = crate::panels::assets::AssetTab::Models;
    h.state_mut().assets_filter = "bridge".into();
    h.run_steps(90);
    let model = crate::ui_tests::assets_label(&h, "bridge");
    double_click(&mut h, model);
    assert!(!h.state().doc.is_prefab());
    assert_eq!(entity_count(&h), before + 1, "a model is added");
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}

/// Unity's tool keys (Q W E R) and F work wherever the pointer is: a
/// person selects in the Hierarchy and presses a key without taking the
/// mouse back to the Scene view. (They used to work only while the view
/// was hovered.) Not while the command palette has the keyboard.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn tool_keys_and_frame_work_with_the_pointer_over_another_panel() {
    use crate::tools::gizmo::GizmoMode;
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    let walker = find(&h.state().doc.scene, "robot-walker");
    run(&mut h, Cmd::Select(Some(walker.clone())));
    // Over the Hierarchy, far from the Scene view.
    h.hover_at(egui::pos2(90.0, 500.0));
    h.run_steps(2);
    for (key, mode) in [
        (egui::Key::E, GizmoMode::Rotate),
        (egui::Key::R, GizmoMode::Scale),
        (egui::Key::W, GizmoMode::Translate),
    ] {
        h.key_press(key);
        h.run_steps(2);
        assert_eq!(h.state().scene_view.gizmo, mode, "{key:?}");
        assert!(!h.state().scene_view.hand);
    }
    h.key_press(egui::Key::Q);
    h.run_steps(2);
    assert!(h.state().scene_view.hand, "Q: the View tool");
    h.key_press(egui::Key::W);
    h.run_steps(2);
    assert!(!h.state().scene_view.hand);

    // F frames the selection: the camera's pivot goes to the entity.
    let at = h.state().doc.scene.get(&walker).unwrap().transform.pos;
    let at = trino_core::Vec3::new(at[0], at[1], at[2]);
    let far = |h: &Harness<'static, App>| {
        let d = h.state().scene_view.cam.target - at;
        d.dot(d).sqrt()
    };
    let before = far(&h);
    assert!(before > 2.0, "the walker is not framed yet ({before})");
    h.key_press(egui::Key::F);
    h.run_steps(60);
    assert!(far(&h) < 1.5, "F framed it: {} m away", far(&h));

    // A chord is not a tool key (Ctrl+R is nothing; Shift+D deselects).
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::R);
    h.run_steps(2);
    assert_eq!(h.state().scene_view.gizmo, GizmoMode::Translate);
    // While the palette has the keyboard, a letter is its text.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    assert!(h.state().palette.is_some());
    h.key_press(egui::Key::E);
    h.run_steps(2);
    assert_eq!(h.state().scene_view.gizmo, GizmoMode::Translate);
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}

/// A rename in the Hierarchy (F2) ends: Enter and a click elsewhere keep
/// the new name, Esc keeps the old one and the selection. (The field asked
/// for the focus on every frame, so no key and no click ever ended it: a
/// real keyboard found it, no test had renamed by keys.) The name starts
/// selected whole, as in Unity: typing replaces it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_hierarchy_rename_ends_with_enter_escape_or_a_click() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    let walker = find(&h.state().doc.scene, "robot-walker");
    // (Its row at the top of the list, whatever the scene's length; every
    // name below still matches the search.)
    h.state_mut().hierarchy_filter = "walker".into();
    run(&mut h, Cmd::Select(Some(walker.clone())));
    let name = |h: &Harness<'static, App>| h.state().doc.scene.get(&walker).unwrap().name.clone();
    let rename = |h: &mut Harness<'static, App>, text: &str| {
        h.key_press(egui::Key::F2);
        h.run_steps(3);
        assert!(h.state().renaming.is_some(), "F2 starts a rename");
        h.event(egui::Event::Text(text.into()));
        h.run_steps(2);
    };

    rename(&mut h, "walker-b");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().renaming.is_none(), "Enter ends the rename");
    assert_eq!(name(&h), "walker-b", "the typed name replaced the old one");
    assert_eq!(h.state().doc.sel.active(), Some(&walker));

    rename(&mut h, "never");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().renaming.is_none(), "Esc ends it");
    assert_eq!(name(&h), "walker-b", "and keeps the old name");
    assert_eq!(
        h.state().doc.sel.active(),
        Some(&walker),
        "Esc was the field's: the entity stays selected"
    );

    // A click elsewhere (the status bar) keeps what was typed.
    rename(&mut h, "walker-c");
    let elsewhere = egui::pos2(640.0, 792.0);
    h.event(egui::Event::PointerMoved(elsewhere));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: elsewhere,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    }
    assert!(h.state().renaming.is_none(), "a click elsewhere ends it");
    assert_eq!(name(&h), "walker-c");

    // One undo step per rename.
    run(&mut h, Cmd::Undo);
    assert_eq!(name(&h), "walker-b");

    // A row the search hides has no field: the rename is dropped instead
    // of waiting to take the keyboard when the row comes back.
    run(&mut h, Cmd::Select(Some(walker.clone())));
    h.state_mut().hierarchy_filter = "no such entity".into();
    h.run_steps(2);
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    assert!(h.state().renaming.is_none());
    // Under a collapsed group, F2 opens the group to show the field.
    h.state_mut().hierarchy_filter.clear();
    let tile = find(&h.state().doc.scene, "tile-0-0-4");
    assert!(tile.len() > 1, "a child of the ground group");
    h.state_mut().collapsed.insert(tile[..1].to_vec());
    run(&mut h, Cmd::Select(Some(tile.clone())));
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    assert!(h.state().renaming.is_some(), "the field is there");
    assert!(!h.state().collapsed.contains(&tile[..1]));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().renaming.is_none());
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}

/// A dialog's Name field takes the keyboard when it opens, and lets it go:
/// Tab (or a click into a size) moves to the dialog's other fields. (The
/// name asked for the focus on every frame, so a value typed into a fake
/// object's size or a material's field went into the name.)
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_dialogs_other_fields_can_take_the_keyboard() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    let name = |h: &Harness<'static, App>| match &h.state().dialog {
        Some(Dialog::FakeObject { name, .. }) => name.clone(),
        _ => panic!("the fake object dialog is open"),
    };
    let dialog = Dialog::fake_object(&h.state().project);
    run(&mut h, Cmd::Open(dialog));
    let first = name(&h);
    // The keyboard starts in the name.
    h.event(egui::Event::Text("-a".into()));
    h.run_steps(2);
    assert_eq!(name(&h), format!("{first}-a"));
    // Tab leaves it, for good: what is typed next is not the name's.
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    h.event(egui::Event::Text("9".into()));
    h.run_steps(3);
    assert_eq!(name(&h), format!("{first}-a"), "the name let the focus go");
    assert!(
        h.ctx.memory(|m| m.focused().is_some()),
        "another field holds it"
    );
    // Enter there is that field's (it ends a typed size): nothing is
    // created. From the name, Enter creates.
    let models = h.state().project.models.len();
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_some(), "the dialog is still open");
    assert_eq!(h.state().project.models.len(), models);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    if h.state().dialog.is_none() {
        let dialog = Dialog::fake_object(&h.state().project);
        run(&mut h, Cmd::Open(dialog));
    }
    // (Esc dropped the focus: the name takes the keyboard again.)
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    assert!(h.state().dialog.is_none(), "Enter in the name creates");
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}

/// The Hierarchy follows a selection made anywhere else (a click in the
/// Scene view, the palette): the row scrolls into view and the groups above
/// it open, as in Unity. (In a scene of hundreds of entities the selected
/// row stayed wherever the list was scrolled.) Once per selection: a group
/// the person closes afterwards stays closed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_hierarchy_shows_what_was_selected_elsewhere() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1280.0, 800.0)) else {
        return;
    };
    // A row of the Hierarchy (the left column), by its name.
    let row = |h: &Harness<'static, App>, name: &str| {
        h.query_all_by_label(name)
            .map(|n| n.rect())
            .find(|r| r.max.x < 400.0)
            .unwrap_or_else(|| panic!("no `{name}` row"))
    };
    let seen = |r: egui::Rect| r.min.y > 90.0 && r.max.y < 790.0;
    let last = h.state().doc.scene.entities.len() - 1;
    let name = h.state().doc.scene.entities[last].name.clone();
    h.run_steps(2);
    assert!(!seen(row(&h, &name)), "the last entity starts out of view");
    run(&mut h, Cmd::Select(Some(vec![last])));
    h.run_steps(4);
    assert!(seen(row(&h, &name)), "its row scrolled into view");

    // A child of a closed group: the group opens.
    let tile = find(&h.state().doc.scene, "tile-0-0-4");
    assert!(tile.len() > 1);
    h.state_mut().collapsed.insert(tile[..1].to_vec());
    h.run_steps(2);
    run(&mut h, Cmd::Select(Some(tile.clone())));
    h.run_steps(4);
    assert!(
        !h.state().collapsed.contains(&tile[..1]),
        "the group opened"
    );
    assert!(seen(row(&h, "tile-0-0-4")));
    // Closed by hand with the child still selected: it stays closed.
    h.state_mut().collapsed.insert(tile[..1].to_vec());
    h.run_steps(4);
    assert!(h.state().collapsed.contains(&tile[..1]));

    // An entity under a prefab instance: an instance starts closed (its
    // parts are a preview) and opens another way. Its child is shown too,
    // and can be renamed (F2 found no row, and did nothing).
    let tree = find(&h.state().doc.scene, "tree-1");
    assert!(h.state().doc.scene.get(&tree).unwrap().prefab.is_some());
    h.state_mut()
        .doc
        .scene
        .get_mut(&tree)
        .unwrap()
        .children
        .push(trino_scene::Entity::new("nest"));
    let nest = [tree.clone(), vec![0]].concat();
    h.run_steps(2);
    assert!(!h.state().expanded.contains(&tree), "closed at first");
    run(&mut h, Cmd::Select(Some(nest.clone())));
    h.run_steps(4);
    assert!(h.state().expanded.contains(&tree), "the instance opened");
    assert!(seen(row(&h, "nest")));
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    assert!(h.state().renaming.is_some(), "its rename field is there");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    // Hidden by the search, a selection is still tried once only: the
    // group above it can be closed and stays closed.
    h.state_mut().hierarchy_filter = "no such entity".into();
    run(&mut h, Cmd::Select(Some(tile.clone())));
    h.run_steps(3);
    h.state_mut().hierarchy_filter.clear();
    h.state_mut().collapsed.insert(tile[..1].to_vec());
    h.run_steps(4);
    assert!(h.state().collapsed.contains(&tile[..1]));
    assert_eq!(errors(&h), 0);
    leave_temp_project(&repo);
}
