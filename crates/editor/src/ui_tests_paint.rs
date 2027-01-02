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
use crate::gizmo::OrbitCam;
use crate::ui_tests::{
    click, evidence, find, leave_temp_project, temp_project_app_with, wait_for, wait_up_to,
};
use crate::ui_tests_tools::{WIDE, crate_at, drag, editor, proj, select};

const DIR: &str = "paint/showcase";

fn paint_of(tmp: &Path, name: &str) -> Option<Paint> {
    let bytes = std::fs::read(tmp.join(format!("{DIR}/{name}.tpnt"))).ok()?;
    Some(Paint::parse(&bytes).expect("a paint file"))
}

/// The vertices with dirt on them.
fn dirty(paint: &Paint) -> Vec<usize> {
    (paint.channels().filter(|(c, _)| *c == Channel::Dirt))
        .flat_map(|(_, t)| t.iter().enumerate())
        .filter_map(|(v, t)| (t.cover > 0).then_some(v))
        .collect()
}

fn dirt(paint: &Paint) -> usize {
    dirty(paint).len()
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

/// A crate a decal burns on the PC draws a copy of itself: a stroke on it
/// shows while the button is down all the same (issue #372).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_stroke_on_a_burned_instance_shows_while_the_button_is_down() {
    let burn = "(version: 18, name: \"s\", entities: [(name: \"mark\", static: true, \
        transform: (pos: (0.0, 1.0, 0.0), rot: (-90.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
        decal: Some((material: \"materials/selftest-decal\", size: (3.0, 3.0, 0.6))), \
        platforms: (pc: Some((decal: Some(Burn))))),])";
    let mark = trino_scene::Scene::from_ron(burn)
        .unwrap()
        .entities
        .remove(0);
    let mut left = crate_at("Left", [0.0, 0.0, 0.0]);
    left.fixed = Some(true);
    let Some((mut h, _tmp, repo)) = editor(vec![left, mark], WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    wait_up_to(&mut h, 60, "the burned copy and no glow", |app| {
        app.scene_overlay().is_some_and(|o| o.copies.len() == 1) && !app.scene_view.flashing()
    });
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    h.hover_at(top(-0.2));
    h.run_steps(3);
    let burned = h.state().scene_view.pixels();
    h.drag_at(top(-0.2));
    h.run_steps(1);
    h.hover_at(top(0.2));
    wait_for(&mut h, "the stroke's instances", |app| {
        app.scene_view.brush.previewing()
    });
    h.hover_at(top(-0.2));
    h.run_steps(3);
    assert!(h.state().scene_view.brush.painting(), "still held");
    assert!(h.state().scene_view.pixels() != burned, "the stroke shows");
    h.drop_at(top(-0.2));
    h.run_steps(3);
    leave_temp_project(&repo);
}

/// A piece merged into a cluster is painted too: while the button is down the
/// cluster is away, its pieces draw, and the stroke shows (issue #378).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_stroke_on_a_merged_piece_shows_while_the_button_is_down() {
    // (Two meshes, or the PC instances them as they are; off the merge's
    // grid lines, or they fall in two squares.)
    let pieces = [("Left", "stone", 0.4), ("Right", "rock", 1.6)].map(|(name, model, x)| {
        let mut e = crate_at(name, [x, 0.0, 1.0]);
        e.model.as_mut().unwrap().path = format!("models/{model}");
        e.fixed = Some(true);
        e.merge = Some(trino_scene::art::MergeDef::Always);
        e
    });
    let Some((mut h, _tmp, repo)) = editor(pieces.into(), WIDE) else {
        return;
    };
    select(&mut h, &["Left"]);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (4.0, 0.0);
    }
    wait_up_to(&mut h, 60, "the cluster and no glow", |app| {
        app.scene_overlay().is_some_and(|o| o.merged.len() == 2) && !app.scene_view.flashing()
    });
    let p = proj(&h);
    let top = |x: f32| p.project(Vec3::new(x, 0.3, 1.0)).expect("on screen");
    h.hover_at(top(0.2));
    h.run_steps(3);
    let merged = h.state().scene_view.pixels();
    h.drag_at(top(0.2));
    h.run_steps(1);
    h.hover_at(top(0.5));
    wait_for(&mut h, "the stroke's instances", |app| {
        app.scene_view.brush.previewing()
    });
    h.hover_at(top(0.2));
    h.run_steps(3);
    assert!(h.state().scene_view.brush.painting(), "still held");
    assert!(h.state().scene_view.pixels() != merged, "the stroke shows");
    h.drop_at(top(0.2));
    h.run_steps(3);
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

type Open = (Harness<'static, App>, tempfile::TempDir, std::path::PathBuf);

/// The brush on `selected`, with a file where the folder of the paint files
/// goes, so that none can be written.
fn brush_blocked(opened: Open, selected: &[&str], radius: f32) -> Open {
    let (mut h, tmp, repo) = opened;
    select(&mut h, selected);
    h.key_press(Key::B);
    h.run_steps(8);
    {
        let s = &mut h.state_mut().scene_view.brush.settings;
        (s.radius, s.falloff) = (radius, 0.0);
    }
    std::fs::write(tmp.path().join("paint"), "in the way").unwrap();
    (h, tmp, repo)
}

/// A short stroke on the top of a crate around `x`, and the wait until the
/// editor says it is not saved.
fn refused_stroke(h: &mut Harness<'static, App>, x: f32) {
    let said = |app: &App| {
        let all = app.log.entries.iter();
        all.filter(|e| e.text.contains("is not saved")).count()
    };
    let before = said(h.state());
    let p = proj(h);
    let top = |x: f32| p.project(Vec3::new(x, 1.0, 0.0)).expect("on screen");
    drag(h, &[top(x - 0.05), top(x + 0.05)]);
    wait_for(h, "the warning", |app| said(app) > before);
}

fn command(h: &mut Harness<'static, App>, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(5);
}

/// Let the paint files be written again, and save.
fn unblock_and_save(h: &mut Harness<'static, App>, tmp: &Path) {
    std::fs::remove_file(tmp.join("paint")).unwrap();
    command(h, Cmd::Save);
}

fn lines(scene: &trino_scene::Scene) -> Vec<&str> {
    let mut of: Vec<&str> = scene.paint_lines().into_iter().map(|l| l.1).collect();
    of.sort_unstable();
    of
}

/// A file that can't be written: the stroke is kept, the rest of the scene
/// saves all the same, and it stays unsaved until a save writes the paint.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_stroke_that_cannot_be_written_stays_unsaved() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some(opened) = editor(entities, WIDE) else {
        return;
    };
    let (mut h, tmp, repo) = brush_blocked(opened, &["Left"], 4.0);
    assert!(!h.state().doc.dirty());
    refused_stroke(&mut h, 0.0);
    assert_eq!(
        lines(&h.state().doc.scene),
        [""; 0],
        "no missing file is named"
    );
    assert!(h.state().doc.dirty(), "and is unsaved");

    // Another edit, and still in the way: the scene file takes the edit.
    let left = find(&h.state().doc.scene, "Left");
    (h.state_mut()
        .doc
        .scene
        .get_mut(&left)
        .unwrap()
        .transform
        .pos) = [0.25, 0.0, 0.0];
    command(&mut h, Cmd::Save);
    let file = tmp.path().join("scenes/showcase.scene.ron");
    let text = std::fs::read_to_string(&file).unwrap();
    let saved = trino_scene::Scene::from_ron(&text).unwrap();
    assert_eq!(saved.get(&left).unwrap().transform.pos, [0.25, 0.0, 0.0]);
    assert_eq!(lines(&saved), [""; 0]);
    assert!(h.state().doc.dirty(), "the paint is not saved");

    unblock_and_save(&mut h, tmp.path());
    assert!(dirt(&paint_of(tmp.path(), "Left").expect("written")) > 0);
    assert_eq!(lines(&h.state().doc.scene), [format!("{DIR}/Left")]);
    assert!(!h.state().doc.dirty(), "saved");
    leave_temp_project(&repo);
}

/// Parts of one prefab instance are named on one entity: the save that writes
/// their kept strokes names every one.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn kept_strokes_on_two_parts_of_an_instance_are_both_named() {
    let part = |name: &str, x: f32| {
        format!(
            "(name: \"{name}\", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
             scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/crate\")))"
        )
    };
    let prefab = format!(
        "(version: 13, root: (name: \"pair\", children: [{}, {}]))",
        part("a", -1.0),
        part("b", 1.0)
    );
    let scene = "(version: 13, name: \"tools\", entities: [(name: \"pair\", \
                 prefab: Some((path: \"prefabs/pair\")))])";
    let Some((mut h, tmp, repo)) = temp_project_app_with(WIDE, move |_, project| {
        std::fs::write(project.join("prefabs/pair.prefab.ron"), prefab).unwrap();
        std::fs::write(project.join("scenes/showcase.scene.ron"), scene).unwrap();
    }) else {
        return;
    };
    h.state_mut().scene_view.cam = OrbitCam::default();
    h.run_steps(6);
    let (mut h, tmp, repo) = brush_blocked((h, tmp, repo), &["pair"], 4.0);
    // (A stroke starts on a model: on one part, wide enough for both.)
    refused_stroke(&mut h, -1.0);
    assert_eq!(h.state().doc.unwritten.len(), 2, "one per part");

    unblock_and_save(&mut h, tmp.path());
    let text = std::fs::read_to_string(tmp.path().join("scenes/showcase.scene.ron")).unwrap();
    let saved = trino_scene::Scene::from_ron(&text).unwrap();
    let named = lines(&saved);
    assert_eq!(named.len(), 2, "{text}");
    for path in named {
        assert!(tmp.path().join(format!("{path}.tpnt")).is_file(), "{path}");
    }
    // (A part by its name below the prefab's root, as an override names it.)
    let instance = saved.entities[0].prefab.as_ref().unwrap();
    let mut targets: Vec<&str> = instance
        .overrides
        .iter()
        .map(|o| o.target.as_str())
        .collect();
    targets.sort_unstable();
    assert_eq!(targets, ["a", "b"], "{text}");
    assert!(!h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// Save As takes the kept stroke to the new scene.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn save_as_takes_the_kept_stroke_along() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some(opened) = editor(entities, WIDE) else {
        return;
    };
    let (mut h, tmp, repo) = brush_blocked(opened, &["Left"], 4.0);
    refused_stroke(&mut h, 0.0);
    command(&mut h, Cmd::SaveSceneAs("copy".into()));
    assert!(h.state().doc.path.ends_with("copy.scene.ron"));
    assert!(tmp.path().join("scenes/copy.scene.ron").is_file());
    assert!(h.state().doc.dirty());

    unblock_and_save(&mut h, tmp.path());
    assert!(dirt(&paint_of(tmp.path(), "Left").expect("written")) > 0);
    assert_eq!(lines(&h.state().doc.scene), [format!("{DIR}/Left")]);
    assert!(!h.state().doc.dirty(), "saved");
    leave_temp_project(&repo);
}

/// A second stroke on an instance with a kept one is painted over it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_second_refused_stroke_keeps_the_first() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some(opened) = editor(entities, WIDE) else {
        return;
    };
    // Each stroke reaches the corners of one side alone.
    let (mut h, tmp, repo) = brush_blocked(opened, &["Left"], 0.6);
    let kept = |h: &Harness<'static, App>| {
        let [stroke] = &h.state().doc.unwritten[..] else {
            panic!("one stroke: {}", h.state().doc.unwritten.len());
        };
        dirty(&Paint::parse(&stroke.now).unwrap())
    };
    refused_stroke(&mut h, -0.4);
    let first = kept(&h);
    refused_stroke(&mut h, 0.4);
    let both = kept(&h);
    assert!(
        first.iter().all(|v| both.contains(v)),
        "{first:?} then {both:?}"
    );
    assert!(both.len() > first.len(), "{first:?} then {both:?}");

    unblock_and_save(&mut h, tmp.path());
    assert_eq!(dirty(&paint_of(tmp.path(), "Left").expect("written")), both);
    assert!(!h.state().doc.dirty());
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

/// A kept stroke follows its entity when the list moves, and a stroke after
/// that is painted over it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_kept_stroke_follows_its_entity_when_the_list_moves() {
    let entities = vec![
        crate_at("First", [-3.0, 0.0, 0.0]),
        crate_at("Left", [0.0, 0.0, 0.0]),
        crate_at("Other", [3.0, 0.0, 0.0]),
    ];
    let Some(opened) = editor(entities, WIDE) else {
        return;
    };
    let (mut h, tmp, repo) = brush_blocked(opened, &["Left"], 0.6);
    refused_stroke(&mut h, -0.4);
    let first = dirty(&Paint::parse(&h.state().doc.unwritten[0].now).unwrap());

    // The entity before it goes: its place in the list is another's now.
    let gone = find(&h.state().doc.scene, "First");
    command(&mut h, Cmd::Delete(gone));
    select(&mut h, &["Left"]);
    refused_stroke(&mut h, 0.4);
    let [stroke] = &h.state().doc.unwritten[..] else {
        panic!("one stroke: {}", h.state().doc.unwritten.len());
    };
    let both = dirty(&Paint::parse(&stroke.now).unwrap());
    assert!(
        first.iter().all(|v| both.contains(v)),
        "{first:?} then {both:?}"
    );

    unblock_and_save(&mut h, tmp.path());
    assert_eq!(dirty(&paint_of(tmp.path(), "Left").expect("written")), both);
    let scene = &h.state().doc.scene;
    let named = |name: &str| scene.get(&find(scene, name)).unwrap().paint.clone();
    assert_eq!(named("Left"), Some(format!("{DIR}/Left")));
    assert_eq!(named("Other"), None);
    assert!(!h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// The same with no stroke after the list moved: the save finds the entity.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_kept_stroke_is_saved_on_its_entity_after_the_list_moves() {
    let entities = vec![
        crate_at("First", [-3.0, 0.0, 0.0]),
        crate_at("Left", [0.0, 0.0, 0.0]),
        crate_at("Other", [3.0, 0.0, 0.0]),
    ];
    let Some(opened) = editor(entities, WIDE) else {
        return;
    };
    let (mut h, tmp, repo) = brush_blocked(opened, &["Left"], 0.6);
    // (Near a corner: the crate has no vertex within reach of its middle.)
    refused_stroke(&mut h, -0.4);
    let gone = find(&h.state().doc.scene, "First");
    command(&mut h, Cmd::Delete(gone));

    unblock_and_save(&mut h, tmp.path());
    assert!(dirt(&paint_of(tmp.path(), "Left").expect("written")) > 0);
    let scene = &h.state().doc.scene;
    let named = |name: &str| scene.get(&find(scene, name)).unwrap().paint.clone();
    assert_eq!(named("Left"), Some(format!("{DIR}/Left")));
    assert_eq!(named("Other"), None);
    assert!(!h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// A kept stroke whose entity is renamed has no place to go: it stays kept,
/// and is written once the name is back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_kept_stroke_waits_for_its_renamed_entity() {
    let entities = vec![crate_at("Left", [0.0, 0.0, 0.0])];
    let Some(opened) = editor(entities, WIDE) else {
        return;
    };
    let (mut h, tmp, repo) = brush_blocked(opened, &["Left"], 4.0);
    refused_stroke(&mut h, 0.0);
    let rename = |h: &mut Harness<'static, App>, from: &str, to: &str| {
        let at = find(&h.state().doc.scene, from);
        h.state_mut().doc.scene.get_mut(&at).unwrap().name = to.into();
        h.state_mut().doc.commit(true);
        h.run_steps(5);
    };
    rename(&mut h, "Left", "Renamed");
    unblock_and_save(&mut h, tmp.path());
    assert_eq!(h.state().doc.unwritten.len(), 1, "kept");
    assert!(h.state().doc.dirty());
    assert_eq!(lines(&h.state().doc.scene), [""; 0]);
    assert!(paint_of(tmp.path(), "Left").is_none());
    let said = |e: &crate::log::Entry| e.text.contains("is not in the scene");
    assert!(h.state().log.entries.iter().any(said), "and said");

    rename(&mut h, "Renamed", "Left");
    command(&mut h, Cmd::Save);
    assert!(dirt(&paint_of(tmp.path(), "Left").expect("written")) > 0);
    assert_eq!(lines(&h.state().doc.scene), [format!("{DIR}/Left")]);
    assert!(!h.state().doc.dirty());
    leave_temp_project(&repo);
}
