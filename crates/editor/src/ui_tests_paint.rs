//! The paint brush (issue #372): a stroke writes its file and names the
//! entity, one undo takes both back, and a stroke over two instances of one
//! model paints both. With the helpers of [`crate::ui_tests`], `#[ignore]`d
//! the same way.

use std::path::Path;

use eframe::egui::Key;
use egui_kittest::Harness;
use trino_asset_pipeline::paint::{Channel, Paint, Texel};
use trino_core::Vec3;

use crate::app::{App, Cmd};
use crate::ui_tests::{click, evidence, find, leave_temp_project, wait_for, wait_up_to};
use crate::ui_tests_tools::{WIDE, crate_at, drag, editor, proj, select};

const DIR: &str = "paint/showcase";

fn paint_of(tmp: &Path, name: &str) -> Option<Paint> {
    let bytes = std::fs::read(tmp.join(format!("{DIR}/{name}.tpnt"))).ok()?;
    Some(Paint::parse(&bytes).expect("a paint file"))
}

fn dirt(paint: &Paint) -> usize {
    (paint.channels().filter(|(c, _)| *c == Channel::Dirt))
        .map(|(_, t)| t.iter().filter(|t| t.cover > 0).count())
        .sum()
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_brush_stroke_is_one_step_and_paints_every_selected_instance() {
    let entities = vec![
        crate_at("Left", [-1.0, 0.0, 0.0]),
        crate_at("Right", [1.0, 0.0, 0.0]),
    ];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left", "Right"]);
    h.key_press(Key::B);
    h.run_steps(3);
    assert!(h.state().scene_view.brush.on, "B takes the brush");
    {
        // Wide enough to reach both crates from between them.
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    let scene_before = h.state().doc.scene.clone();
    // Across both tops, starting on a crate.
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    let path = [top(-1.0), top(0.0), top(1.0)];
    assert!(paint_of(tmp.path(), "Left").is_none());
    drag(&mut h, &path);
    wait_for(&mut h, "the paint files", |_| {
        tmp.path().join(format!("{DIR}/Right.tpnt")).is_file()
    });
    evidence(&mut h, "paint_stroke.png");
    for name in ["Left", "Right"] {
        let paint = paint_of(tmp.path(), name).expect("painted");
        assert!(dirt(&paint) > 0, "{name} has dirt");
    }
    let scene = &h.state().doc.scene;
    for name in ["Left", "Right"] {
        let entity = scene.get(&find(scene, name)).unwrap();
        assert_eq!(entity.paint.as_deref(), Some(&*format!("{DIR}/{name}")));
    }
    // Still the selection, and no box select under the brush.
    assert_eq!(h.state().doc.selection().len(), 2);

    // One undo takes back the lines and both files, and there is no more.
    let painted = h.state().doc.scene.clone();
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, Key::Z);
    h.run_steps(5);
    assert!(h.state().doc.scene == scene_before, "the lines went back");
    assert!(paint_of(tmp.path(), "Left").is_none(), "and the files");
    assert!(paint_of(tmp.path(), "Right").is_none());
    assert!(!h.state().doc.can_undo(), "one step");
    h.key_press_modifiers(
        eframe::egui::Modifiers::COMMAND | eframe::egui::Modifiers::SHIFT,
        Key::Z,
    );
    h.run_steps(5);
    assert!(h.state().doc.scene == painted, "redone");
    assert!(dirt(&paint_of(tmp.path(), "Left").unwrap()) > 0);

    // A second stroke, erasing, changes no line: a step of the file alone.
    h.state_mut().scene_view.brush.settings.tool = trino_asset_pipeline::paint::Tool::Erase;
    let before = std::fs::read(tmp.path().join(format!("{DIR}/Left.tpnt"))).unwrap();
    drag(&mut h, &path);
    let read = || std::fs::read(tmp.path().join(format!("{DIR}/Left.tpnt"))).unwrap();
    wait_for(&mut h, "the erased file", |_| read() != before);
    assert!(h.state().doc.scene == painted);
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, Key::Z);
    h.run_steps(5);
    assert_eq!(read(), before, "the stroke alone went back");
    leave_temp_project(&repo);
}

/// Once the products have the paint, the view draws it from them (the
/// brush's own mask is gone): not as it drew the unpainted crate.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_view_draws_a_painted_instance_from_the_products() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    // (A new selection glows for 0.6 s: a picture with it never comes back.)
    wait_up_to(&mut h, 30, "the selection's glow to end", |app| {
        !app.scene_view.flashing()
    });
    let bare = h.state().scene_view.pixels();
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    drag(&mut h, &[top(-0.2), top(0.2)]);
    wait_for(&mut h, "the products to have the paint", |app| {
        let brush = &app.scene_view.brush;
        !brush.painting() && !brush.previewing()
    });
    h.run_steps(3);
    assert!(paint_of(tmp.path(), "Left").is_some());
    let painted = h.state().scene_view.pixels();
    assert!(painted != bare, "the view draws the products' mask");
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, Key::Z);
    // (The products are made again: slow on a loaded machine.)
    let start = std::time::Instant::now();
    loop {
        let view = &h.state().scene_view;
        let now = view.pixels();
        if now == bare {
            break;
        }
        assert!(
            start.elapsed().as_secs() < 120,
            "the bare crate never came back: {} of {} bytes differ, glowing {}, previewing {}",
            now.iter().zip(&bare).filter(|(a, b)| a != b).count(),
            bare.len(),
            view.flashing(),
            view.brush.previewing(),
        );
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    leave_temp_project(&repo);
}

/// A duplicate carries its original's `paint:` line: painting it makes a file
/// of its own, and the original's stays.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_duplicate_paints_a_file_of_its_own() {
    let entities = vec![crate_at("Left", [-1.0, 0.0, 0.0])];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        // Over the corners: a crate has no vertex in the middle of its top.
        (s.radius, s.falloff) = (1.0, 0.0);
    }
    let stroke = |h: &mut Harness<'static, App>, x: f32| {
        let p = proj(h);
        let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
        drag(h, &[top(x - 0.2), top(x + 0.2)]);
    };
    stroke(&mut h, -1.0);
    wait_for(&mut h, "the file", |_| {
        paint_of(tmp.path(), "Left").is_some()
    });
    let original = std::fs::read(tmp.path().join(format!("{DIR}/Left.tpnt"))).unwrap();

    // The copy, beside it, with the same line.
    let mut copy = {
        let scene = &h.state().doc.scene;
        scene.get(&find(scene, "Left")).unwrap().clone()
    };
    copy.name = "Right".into();
    copy.transform.pos = [1.0, 0.0, 0.0];
    h.state_mut().doc.scene.entities.push(copy);
    h.state_mut().doc.commit(true);
    select(&mut h, &["Right"]);
    h.run_steps(5);
    h.state_mut().scene_view.brush.settings.channel = Channel::Wet;
    stroke(&mut h, 1.0);
    wait_for(&mut h, "its own file", |_| {
        paint_of(tmp.path(), "Right").is_some()
    });
    let now = std::fs::read(tmp.path().join(format!("{DIR}/Left.tpnt"))).unwrap();
    assert_eq!(now, original, "the original's paint stays");
    let scene = &h.state().doc.scene;
    let line = |name: &str| scene.get(&find(scene, name)).unwrap().paint.clone();
    assert_eq!(line("Left"), Some(format!("{DIR}/Left")));
    assert_eq!(line("Right"), Some(format!("{DIR}/Right")));
    assert!(dirt(&paint_of(tmp.path(), "Right").unwrap()) > 0, "a copy");
    leave_temp_project(&repo);
}

/// A file written by someone else during a stroke (`paint fill` from a
/// shell) stays: the stroke is not written over it, and the editor says so.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_stroke_never_writes_over_an_outside_edit() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    let path = [top(-0.2), top(0.2)];
    drag(&mut h, &path);
    let file = tmp.path().join(format!("{DIR}/Left.tpnt"));
    wait_for(&mut h, "the file", |_| file.is_file());
    let first = Paint::parse(&std::fs::read(&file).unwrap()).unwrap();

    // Pressed, and before the button goes up the file gets another channel.
    h.state_mut().scene_view.brush.settings.channel = Channel::Occlusion;
    h.hover_at(path[0]);
    h.run_steps(2);
    h.drag_at(path[0]);
    h.run_steps(1);
    wait_for(&mut h, "the instance", |app| app.scene_view.brush.loaded());
    let mut theirs = first.clone();
    theirs.channel_mut(Channel::Wet)[0] = Texel {
        value: 200,
        cover: 255,
    };
    let theirs = theirs.write();
    std::fs::write(&file, &theirs).unwrap();
    h.hover_at(path[1]);
    h.run_steps(1);
    h.drop_at(path[1]);
    h.run_steps(3);
    assert_eq!(std::fs::read(&file).unwrap(), theirs, "their edit stays");
    let said = h.state().log.entries.iter();
    assert!(
        said.into_iter()
            .any(|e| e.text.contains("changed while you painted")),
        "and the editor says so"
    );
    leave_temp_project(&repo);
}

/// A file that can't be written is said, not drawn as saved, and the scene
/// stays unsaved until a save writes it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_stroke_that_cannot_be_written_stays_unsaved() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    // A file where the folder of the paint files goes.
    std::fs::write(tmp.path().join("paint"), "in the way").unwrap();
    assert!(!h.state().doc.dirty());
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    drag(&mut h, &[top(-0.2), top(0.2)]);
    wait_for(&mut h, "the warning", |app| {
        let said = &app.log.entries;
        said.iter().any(|e| e.text.contains("is not saved"))
    });
    let name = |app: &App| {
        let scene = &app.doc.scene;
        scene.get(&find(scene, "Left")).unwrap().paint.clone()
    };
    assert_eq!(name(h.state()), None, "the scene names no missing file");
    assert!(h.state().doc.dirty(), "and is unsaved");

    // Still in the way: the save fails, and it stays unsaved.
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(5);
    assert!(h.state().doc.dirty());

    std::fs::remove_file(tmp.path().join("paint")).unwrap();
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(5);
    assert!(dirt(&paint_of(tmp.path(), "Left").expect("written")) > 0);
    assert_eq!(name(h.state()).as_deref(), Some(&*format!("{DIR}/Left")));
    assert!(!h.state().doc.dirty(), "saved");
    leave_temp_project(&repo);
}

/// A stroke's file is written at once, its scene's line waits for the save:
/// what discards the scene's edits puts the file back too, and the undo of a
/// revert paints it again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn discarding_the_scene_takes_back_its_paint() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    let path = [top(-0.2), top(0.2)];
    let file = tmp.path().join(format!("{DIR}/Left.tpnt"));
    drag(&mut h, &path);
    wait_for(&mut h, "the file", |_| file.is_file());
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(5);
    let saved = std::fs::read(&file).unwrap();

    // Another channel, on an instance the scene names already: then reverted.
    h.state_mut().scene_view.brush.settings.channel = Channel::Occlusion;
    drag(&mut h, &path);
    wait_for(&mut h, "the second stroke", |_| {
        std::fs::read(&file).unwrap() != saved
    });
    let twice = std::fs::read(&file).unwrap();
    h.state_mut().cmds.push(Cmd::Revert);
    h.run_steps(5);
    assert_eq!(std::fs::read(&file).unwrap(), saved, "reverted");
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, Key::Z);
    h.run_steps(5);
    assert_eq!(std::fs::read(&file).unwrap(), twice, "and brought back");

    // An edit of the scene, then leaving without saving.
    h.state_mut().doc.scene.entities[0].transform.pos[0] = 3.0;
    h.state_mut().doc.commit(true);
    h.state_mut().cmds.push(Cmd::Quit);
    h.run_steps(5);
    click(&mut h, "Don't Save");
    h.run_steps(5);
    assert_eq!(std::fs::read(&file).unwrap(), saved, "discarded");
    leave_temp_project(&repo);
}

/// A scene that changes under the brush (an outside reload) has its entities
/// elsewhere: the stroke is dropped, nothing is written.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scene_that_changes_mid_stroke_drops_the_stroke() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some((mut h, tmp, repo)) = editor(entities, WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    let p = proj(&h);
    let at = p.project(Vec3::new(0.0, 1.0, 0.0)).expect("on screen");
    h.hover_at(at);
    h.run_steps(2);
    h.drag_at(at);
    h.run_steps(1);
    assert!(h.state().scene_view.brush.painting());
    let other = crate_at("First", [3.0, 0.0, 0.0]);
    h.state_mut().doc.scene.entities.insert(0, other);
    h.state_mut().doc.commit(true);
    h.run_steps(3);
    assert!(!h.state().scene_view.brush.painting(), "dropped");
    h.drop_at(at);
    h.run_steps(3);
    assert!(paint_of(tmp.path(), "Left").is_none());
    assert!(paint_of(tmp.path(), "First").is_none());
    leave_temp_project(&repo);
}
