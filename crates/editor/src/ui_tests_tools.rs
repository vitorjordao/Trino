//! Headless flows of the transform tools (issue #332, ADR 0101): each toggle
//! by its button, its key and its menu, what it changes in a drag, and one
//! undo step a drag. The maths are in `tools/`'s own tests. With the helpers
//! of [`crate::ui_tests`], `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests -- --ignored --test-threads=1
//! ```

use std::path::Path;

use eframe::egui::{self, Key, Modifiers, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_core::Vec3;
use trino_scene::{ColliderComponent, Entity, ModelComponent, Scene, ShapeDef, Transform};

use crate::app::{App, Cmd, Tab};
use crate::gizmo::{OrbitCam, Proj};
use crate::ops;
use crate::tools::gizmo::{Gizmo, GizmoMode, Handle};
use crate::tools::snap::{FILE, Steps};
use crate::tools::targets::Work;
use crate::tools::{Look, Pivot, Space, Tools};
use crate::ui_tests::{
    click, evidence, find, leave_temp_project, set_value, temp_project_app_with, wait_for,
};

/// The unit crate; its origin is the middle of its bottom.
pub(crate) fn crate_at(name: &str, pos: [f32; 3]) -> Entity {
    let mut e = Entity::new(name).at(pos);
    e.model = Some(ModelComponent {
        path: "models/crate".into(),
        ..Default::default()
    });
    e
}

fn placed(mut e: Entity, rot: [f32; 3], scale: [f32; 3]) -> Entity {
    (e.transform.rot, e.transform.scale) = (rot, scale);
    e
}

/// The editor on a scene of `entities`, seen from the front and above.
pub(crate) fn editor(
    entities: Vec<Entity>,
    size: Vec2,
) -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    let mut scene = Scene::new("tools");
    scene.entities = entities;
    let text = scene.to_ron();
    let (mut h, tmp, repo) = temp_project_app_with(size, move |_: &Path, project: &Path| {
        std::fs::write(project.join("scenes/showcase.scene.ron"), text).unwrap();
    })?;
    h.state_mut().scene_view.cam = OrbitCam::default();
    h.run_steps(6);
    Some((h, tmp, repo))
}

pub(crate) const WIDE: Vec2 = Vec2::new(1600.0, 940.0);

pub(crate) fn tools<'a>(h: &'a Harness<'static, App>) -> &'a Tools {
    &h.state().scene_view.tools
}

pub(crate) fn select(h: &mut Harness<'static, App>, names: &[&str]) {
    let paths: Vec<Vec<usize>> = names
        .iter()
        .map(|n| find(&h.state().doc.scene, n))
        .collect();
    h.state_mut().cmds.push(Cmd::SelectMany(paths));
    h.run_steps(5);
}

fn transform(h: &Harness<'static, App>, name: &str) -> Transform {
    let scene = &h.state().doc.scene;
    scene.get(&find(scene, name)).unwrap().transform
}

fn at(h: &Harness<'static, App>, name: &str) -> Vec3 {
    let scene = &h.state().doc.scene;
    ops::world_position(scene, &find(scene, name)).unwrap()
}

pub(crate) fn near(a: Vec3, b: Vec3) -> bool {
    let d = a - b;
    d.dot(d).sqrt() < 2e-3
}

pub(crate) fn proj(h: &Harness<'static, App>) -> Proj {
    // (The view's top-right corner anchors the axis widget.)
    let widget = h.get_by_label("View orientation").rect().center();
    let (iw, ih) = h.state().scene_view.internal_size();
    let rect = egui::Rect::from_min_size(
        egui::pos2(widget.x + 48.0 - iw as f32, widget.y - 52.0),
        egui::vec2(iw as f32, ih as f32),
    );
    Proj::new(&h.state().scene_view.cam.camera(), (iw, ih), rect)
}

/// The gizmo the view draws now.
pub(crate) fn gizmo(h: &mut Harness<'static, App>) -> Gizmo {
    let proj = proj(h);
    let doc = &h.state().doc;
    let sel = doc.sel.active().cloned().unwrap();
    let t = tools(h);
    let own = t.space == Space::Local || h.state().scene_view.gizmo == GizmoMode::Scale;
    let frame = if own {
        crate::tools::group::Frame::of(&doc.scene, &sel).unwrap()
    } else {
        crate::tools::group::Frame::WORLD
    };
    Gizmo::new(&proj, ops::world_position(&doc.scene, &sel).unwrap(), frame)
}

/// Hold the button from the first place to the last, through the others.
pub(crate) fn drag(h: &mut Harness<'static, App>, path: &[Pos2]) {
    h.hover_at(path[0]);
    h.run_steps(2);
    h.drag_at(path[0]);
    h.run_steps(1);
    for p in &path[1..] {
        h.hover_at(*p);
        h.run_steps(1);
    }
    h.run_steps(1);
    h.drop_at(*path.last().unwrap());
    h.run_steps(3);
}

/// One undo puts back `before` and says there is no more; a redo the drag.
pub(crate) fn one_undo_step(h: &mut Harness<'static, App>, before: &Scene) {
    let after = h.state().doc.scene.clone();
    assert!(after != *before, "the drag changed something");
    assert!(h.state_mut().doc.undo());
    assert!(h.state().doc.scene == *before, "all of it in one step");
    assert!(!h.state().doc.can_undo(), "one step");
    assert!(h.state_mut().doc.redo());
    assert!(h.state().doc.scene == after);
    h.run_steps(3);
}

pub(crate) fn no_errors(h: &Harness<'static, App>) {
    let all = h.state().log.entries.iter();
    let errors = all.filter(|e| e.level == crate::log::Level::Error);
    assert_eq!(errors.map(|e| &e.text).collect::<Vec<_>>(), [""; 0]);
}

/// The acceptance line of issue #332: a selection under rotated, scaled and
/// mirrored parents, turned 90 degrees about its center on the ring, is
/// where the sums say, in one undo step.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_selection_turns_90_degrees_about_its_center() {
    // Two crates either side of the center under one parent, a small one
    // off to a side under another.
    let center = Vec3::new(1.0, 1.0, 0.5);
    let mut left = placed(
        Entity::new("left").at([1.0, 0.5, 0.5]),
        [0.0, 30.0, 0.0],
        [2.0, 1.0, 0.5],
    );
    left.children = vec![
        crate_at("a", [1.0, 0.0, 1.0]),
        crate_at("b", [-1.0, 0.0, -1.0]),
    ];
    let mut right = placed(
        Entity::new("right").at([0.0, 1.0, 1.0]),
        [0.0, -45.0, 0.0],
        [-1.0, 1.5, 0.7],
    );
    right.children = vec![placed(
        crate_at("c", [0.2, 0.0, 0.1]),
        [0.0, 15.0, 0.0],
        [0.1; 3],
    )];
    let Some((mut h, _tmp, repo)) = editor(vec![left, right], WIDE) else {
        return;
    };
    let names = ["a", "b", "c"];
    select(&mut h, &names);
    h.key_press(Key::E);
    h.run_steps(2);
    click(&mut h, "Pivot at the center");
    click(&mut h, "Snap to steps");
    assert_eq!(tools(&h).pivot, Pivot::Center);
    assert!(tools(&h).snap);

    let before = h.state().doc.scene.clone();
    let was = names.map(|n| at(&h, n));
    let proj = proj(&h);
    // Press the ring where no other crosses it, and go a quarter along it as
    // it is seen, a slanted circle: from above with the clock, which is +90
    // about Y.
    let g = Gizmo::new(&proj, center, crate::tools::group::Frame::WORLD);
    let on = |deg: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        let r = g.len * crate::tools::gizmo::RING;
        proj.project(center + Vec3::new(c, 0.0, s) * r).unwrap()
    };
    let taken = (0..16)
        .map(|i| i as f32 * 22.5)
        .find(|a| g.hit(&proj, GizmoMode::Rotate, on(*a)) == Some(Handle::Ring(1)))
        .unwrap();
    let path: Vec<Pos2> = (0..=10).map(|i| on(taken - i as f32 * 9.0)).collect();
    drag(&mut h, &path);
    evidence(&mut h, "tools-turned-90.png");

    let quarter = |v: Vec3| Vec3::new(v.z, v.y, -v.x);
    let scene = h.state().doc.scene.clone();
    for (i, n) in names.iter().enumerate() {
        let want = center + quarter(was[i] - center);
        assert!(near(at(&h, n), want), "{n}: {:?} {want:?}", at(&h, n));
        // It faces where the turn takes it, and only place and rotation are
        // written.
        let (now, old) = (transform(&h, n), before.get(&find(&before, n)).unwrap());
        assert_eq!(now.scale, old.transform.scale, "{n}");
        assert!((now.rot[1] - old.transform.rot[1]).abs() > 80.0, "{n}");
    }
    for n in ["left", "right"] {
        let path = find(&scene, n);
        assert_eq!(
            scene.get(&path).unwrap().transform,
            before.get(&path).unwrap().transform,
            "{n}"
        );
    }
    one_undo_step(&mut h, &before);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// X, the button and the View menu: a drag on the red axis goes along the
/// world's X, or along the entity's own.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn local_axes_by_button_key_and_menu() {
    let turned = placed(crate_at("a", [0.0; 3]), [0.0, 60.0, 0.0], [1.0; 3]);
    let Some((mut h, _tmp, repo)) = editor(vec![turned], WIDE) else {
        return;
    };
    select(&mut h, &["a"]);
    assert_eq!(tools(&h).space, Space::World);
    click(&mut h, "Local axes");
    assert_eq!(tools(&h).space, Space::Local);
    h.key_press(Key::X);
    h.run_steps(2);
    assert_eq!(tools(&h).space, Space::World);
    let moved = |h: &mut Harness<'static, App>| {
        let before = h.state().doc.scene.clone();
        let (g, proj) = (gizmo(h), proj(h));
        let along = |k: f32| {
            let p = g.origin + g.frame.axes[0] * (g.len * k);
            proj.project(p).unwrap()
        };
        drag(h, &[along(0.8), along(1.2), along(1.6)]);
        one_undo_step(h, &before);
        let d = at(h, "a");
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
        d
    };
    let d = moved(&mut h);
    assert!(d.x > 0.3 && d.y.abs() + d.z.abs() < 1e-3, "{d:?}");
    click(&mut h, "View");
    click(&mut h, "Local axes (X)");
    assert_eq!(tools(&h).space, Space::Local);
    let d = moved(&mut h);
    // Its own X, 60 degrees around Y from the world's.
    let own = Vec3::new(0.5, 0.0, -(3f32.sqrt()) / 2.0);
    let far = d.dot(own);
    assert!(far > 0.3 && near(d, own * far), "{d:?}");

    // The Scale and the Shape tool's are always the entity's: the button and
    // the menu's item say they change nothing there.
    let says = |h: &Harness<'static, App>| {
        let hint = h.query_all_by_label_contains("always along the entity's own axes");
        hint.count() > 0
    };
    for (key, none) in [
        (Key::W, false),
        (Key::E, false),
        (Key::R, true),
        (Key::T, true),
    ] {
        h.key_press(key);
        h.run_steps(2);
        h.hover_at(h.get_by_label("Local axes").rect().center());
        h.run_steps(8);
        assert_eq!(says(&h), none, "{key:?}");
        h.hover_at(Pos2::new(700.0, 500.0));
        h.run_steps(4);
        assert!(!says(&h));
        click(&mut h, "View");
        h.hover_at(h.get_by_label("Local axes (X)").rect().center());
        h.run_steps(8);
        assert_eq!(says(&h), none, "the menu's, {key:?}");
        h.key_press(Key::Escape);
        h.run_steps(4);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Z, the button and the View menu: a stretch of two about the active one
/// leaves it where it is; about the center both go.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_pivot_by_button_key_and_menu() {
    let two = vec![
        crate_at("a", [-1.0, 0.0, 0.0]),
        crate_at("b", [1.0, 0.0, 0.0]),
    ];
    let Some((mut h, _tmp, repo)) = editor(two, WIDE) else {
        return;
    };
    select(&mut h, &["a", "b"]);
    h.key_press(Key::R);
    h.run_steps(2);
    let stretched = |h: &mut Harness<'static, App>, pivot: Vec3| {
        let before = h.state().doc.scene.clone();
        let proj = proj(h);
        let o = proj.project(pivot).unwrap();
        // The middle handle: a hundred pixels out is twice the size.
        drag(h, &[o, o + Vec2::new(20.0, 0.0), o + Vec2::new(60.0, 0.0)]);
        one_undo_step(h, &before);
        let now = [at(h, "a"), at(h, "b")];
        let s = transform(h, "a").scale;
        assert!(s[0] > 1.1 && s == [s[0]; 3], "{s:?}");
        assert_eq!(transform(h, "b").scale, s);
        assert!(h.state_mut().doc.undo());
        select(h, &["a", "b"]);
        (now, s[0])
    };
    let ([a, b], k) = stretched(&mut h, Vec3::new(-1.0, 0.0, 0.0));
    assert!(near(a, Vec3::new(-1.0, 0.0, 0.0)));
    assert!(near(b, Vec3::new(-1.0 + 2.0 * k, 0.0, 0.0)), "{b:?} {k}");
    h.key_press(Key::Z);
    h.run_steps(2);
    assert_eq!(tools(&h).pivot, Pivot::Center);
    // (The crates stand on y = 0: their middle is half a metre up.)
    let ([a, b], k) = stretched(&mut h, Vec3::new(0.0, 0.5, 0.0));
    let y = 0.5 - 0.5 * k;
    assert!(near(a, Vec3::new(-k, y, 0.0)), "{a:?} {k}");
    assert!(near(b, Vec3::new(k, y, 0.0)), "{b:?} {k}");
    click(&mut h, "Pivot at the center");
    assert_eq!(tools(&h).pivot, Pivot::Active);
    click(&mut h, "View");
    click(&mut h, "Pivot at the center (Z)");
    assert_eq!(tools(&h).pivot, Pivot::Center);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The settings beside the magnet: a session's own steps, saved for the
/// project as a file that a running editor and the next one read, and the
/// absolute grid.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn snap_steps_of_the_session_and_of_the_project() {
    let Some((mut h, tmp, repo)) = editor(vec![crate_at("a", [0.13, 0.0, 0.0])], WIDE) else {
        return;
    };
    let file = tmp.path().join(FILE);
    select(&mut h, &["a"]);
    assert_eq!(tools(&h).steps(), Steps::default());
    assert!(!file.exists(), "nothing is written before it is asked for");
    click(&mut h, "Snap to steps");
    let moved = |h: &mut Harness<'static, App>| {
        let before = h.state().doc.scene.clone();
        let (g, proj) = (gizmo(h), proj(h));
        let along = |by: f32| {
            let p = g.origin + Vec3::new(g.len * 0.8 + by, 0.0, 0.0);
            proj.project(p).unwrap()
        };
        drag(h, &[along(0.0), along(0.5), along(1.1)]);
        one_undo_step(h, &before);
        let x = transform(h, "a").pos[0];
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
        x
    };
    assert_eq!(moved(&mut h), 0.13 + 1.0, "whole quarters from the start");

    click(&mut h, "Snap settings");
    set_value(&mut h, "Move step", 0.4);
    set_value(&mut h, "Rotate step", 45.0);
    set_value(&mut h, "Scale step", 0.5);
    evidence(&mut h, "tools-snap-settings.png");
    let own = Steps {
        length: 0.4,
        angle: 45.0,
        scale: 0.5,
        grid: false,
    };
    assert_eq!((tools(&h).steps(), tools(&h).session), (own, Some(own)));
    assert_eq!(tools(&h).project, Steps::default());
    assert!(!file.exists(), "the session's alone");
    click(&mut h, "Use the project's");
    assert_eq!(tools(&h).steps(), Steps::default());
    set_value(&mut h, "Move step", 0.4);
    click(&mut h, "Absolute grid");
    click(&mut h, "Save for the project");
    let saved = Steps {
        length: 0.4,
        grid: true,
        ..Steps::default()
    };
    assert_eq!((tools(&h).project, tools(&h).session), (saved, None));
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(Steps::parse(&text).unwrap(), saved, "{text}");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_label("Move step").is_none(), "closed");
    assert!(
        h.state().doc.sel.active().is_some(),
        "and that is all Esc did"
    );
    let x = moved(&mut h);
    assert_eq!(x, 1.2, "a multiple of the step, not of the way");

    // Edited outside: a running editor follows; a broken file is an error in
    // the Console and changes nothing.
    std::fs::write(&file, "(version: 1, snap: (move: 2.0))").unwrap();
    wait_for(&mut h, "the project's steps", |a| {
        a.scene_view.tools.steps().length == 2.0
    });
    assert!(!tools(&h).steps().grid);
    no_errors(&h);
    std::fs::write(&file, "(version: 1, snap: (move: 0.0))").unwrap();
    wait_for(&mut h, "the error", |a| a.log.counts().1 > 0);
    assert_eq!(tools(&h).steps().length, 2.0);

    // The next editor on the project starts with them.
    std::fs::write(&file, saved.to_ron()).unwrap();
    let next = Harness::builder()
        .with_size(WIDE)
        .wgpu()
        .build_eframe(|cc| App::new(cc));
    assert_eq!(next.state().scene_view.tools.steps(), saved);
    leave_temp_project(&repo);
}

/// The toggles in the snap settings, and the keys that stand for them: V
/// takes a vertex to a vertex, Ctrl + Shift slides over what is there.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn vertex_and_surface_snap_by_toggle_and_by_key() {
    let table = placed(
        crate_at("table", [-2.0, 0.0, 0.0]),
        [0.0; 3],
        [2.0, 1.0, 2.0],
    );
    let slope = placed(
        crate_at("slope", [1.5, 0.0, -2.0]),
        [20.0, 0.0, 0.0],
        [2.0; 3],
    );
    let all = vec![crate_at("a", [0.5, 0.0, 1.5]), table, slope];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    select(&mut h, &["a"]);
    let start = transform(&h, "a");
    let before = h.state().doc.scene.clone();
    let p = proj(&h);
    let px = |v: Vec3| p.project(v).unwrap();
    // A corner of its top onto one of the table's.
    let (own, other) = (Vec3::new(0.0, 1.0, 2.0), Vec3::new(-1.0, 1.0, 1.0));
    let by_vertex = |h: &mut Harness<'static, App>| {
        drag(h, &[px(own), px(own) + Vec2::new(9.0, 9.0), px(other)]);
        one_undo_step(h, &before);
        let moved = at(h, "a") - Vec3::new(0.5, 0.0, 1.5);
        assert!(near(moved, other - own), "{moved:?}");
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    };
    click(&mut h, "Snap settings");
    click(&mut h, "Vertex snap (hold V)");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(tools(&h).vertex);
    by_vertex(&mut h);
    h.state_mut().scene_view.tools.vertex = false;
    h.key_down(Key::V);
    h.run_steps(2);
    by_vertex(&mut h);
    h.key_up(Key::V);
    h.run_steps(2);

    // Its center onto the middle of the table's top, and with alignment onto
    // the slope's.
    let middle = px(Vec3::new(0.5, 0.0, 1.5));
    let top = Vec3::new(-2.0, 1.0, 0.0);
    let onto = |h: &mut Harness<'static, App>, to: Vec3, m: Modifiers| {
        h.event(egui::Event::PointerMoved(middle));
        h.input_mut().modifiers = m;
        drag(h, &[middle, middle + Vec2::new(-30.0, -30.0), px(to)]);
        h.input_mut().modifiers = Modifiers::NONE;
        one_undo_step(h, &before);
        let landed = (at(h, "a"), transform(h, "a").rot);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
        landed
    };
    let keys = Modifiers {
        ctrl: true,
        shift: true,
        command: true,
        ..Modifiers::NONE
    };
    let (pos, rot) = onto(&mut h, top, keys);
    assert!(near(pos, top), "{pos:?}");
    assert_eq!(rot, start.rot);
    // Without the keys the same drag is a move over the screen's plane.
    let (pos, _) = onto(&mut h, top, Modifiers::NONE);
    assert!(!near(pos, top), "{pos:?}");
    click(&mut h, "Snap settings");
    click(&mut h, "Surface snap (hold Ctrl + Shift)");
    click(&mut h, "Align to the surface");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(tools(&h).surface && tools(&h).align);
    let m = ops::world_matrix(&before, &find(&before, "slope")).unwrap();
    let on = m.transform_point(Vec3::new(0.0, 1.0, 0.0));
    let (pos, rot) = onto(&mut h, on, Modifiers::NONE);
    assert!(near(pos, on), "{pos:?} {on:?}");
    assert!((rot[0] - 20.0).abs() < 0.05, "{rot:?}");
    assert!(rot[1].abs() + rot[2].abs() < 0.05, "{rot:?}");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Press the green arrow of the active entity and go up, the button still
/// down at the end. How the arrow goes on the screen, a pixel long.
pub(crate) fn hold_up(h: &mut Harness<'static, App>, keys: Modifiers) -> (Pos2, Vec2) {
    let (g, p) = (gizmo(h), proj(h));
    let px = |k: f32| {
        p.project(g.origin + Vec3::new(0.0, g.len * k, 0.0))
            .unwrap()
    };
    let (from, way) = (px(0.8), (px(0.8) - px(0.2)).normalized());
    h.hover_at(from);
    h.run_steps(2);
    h.input_mut().modifiers = keys;
    h.drag_at(from);
    h.run_steps(1);
    for k in [20.0, 55.0] {
        h.hover_at(from + way * k);
        h.run_steps(1);
    }
    assert!(tools(h).dragging());
    (from, way)
}

/// With the button down: Delete takes the entity away and no other one its
/// place in the drag, Esc puts it back and the undo steps are what they
/// were, Ctrl+Z is an undo of the drag. The mouse goes on after each and
/// moves nothing.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drag_ends_with_what_it_dragged() {
    let all = [("a", -2.0), ("b", 0.0), ("c", 2.0)]
        .map(|(n, x)| crate_at(n, [x, 0.0, 0.0]))
        .to_vec();
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let go_on = |h: &mut Harness<'static, App>, (from, way): (Pos2, Vec2)| {
        for k in [70.0, 90.0] {
            h.hover_at(from + way * k);
            h.run_steps(1);
        }
        h.drop_at(from + way * 90.0);
        h.input_mut().modifiers = Modifiers::NONE;
        h.run_steps(3);
        assert!(!tools(h).dragging());
    };

    // Esc, also with Ctrl held to snap.
    for keys in [Modifiers::NONE, Modifiers::COMMAND | Modifiers::CTRL] {
        select(&mut h, &["a"]);
        let held = hold_up(&mut h, keys);
        assert!(at(&h, "a").y > 0.1);
        h.key_press_modifiers(keys, Key::Escape);
        h.run_steps(2);
        assert!(h.state().doc.scene == before, "all put back");
        assert!(!tools(&h).dragging());
        go_on(&mut h, held);
        assert!(h.state().doc.scene == before);
        assert_eq!(h.state().doc.selection(), [vec![0]], "still selected");
        assert!(!h.state().doc.can_undo(), "no step");
    }
    // (And with no drag Esc is the selection's again.)
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().doc.sel.active(), None);

    // Ctrl+Z.
    select(&mut h, &["a"]);
    let held = hold_up(&mut h, Modifiers::NONE);
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    h.key_press_modifiers(ctrl, Key::Z);
    h.run_steps(2);
    assert!(h.state().doc.scene == before);
    go_on(&mut h, held);
    assert!(h.state().doc.scene == before);
    assert!(h.state_mut().doc.redo(), "the drag is what a redo does");
    assert!(at(&h, "a").y > 0.1);
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);

    // Delete: "b" is where "a" was in the list.
    select(&mut h, &["a"]);
    let held = hold_up(&mut h, Modifiers::NONE);
    h.key_press(Key::Delete);
    h.run_steps(2);
    go_on(&mut h, held);
    assert!(h.state().doc.scene.entities[..] == before.entities[1..]);
    assert!(h.state_mut().doc.undo());
    assert!(h.state().doc.scene == before, "one step");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// A drag is over once its view is out of sight, wherever the button is let
/// go: brought back by a click on its tab, by the game's end or by a
/// command, the entity stays where it was last seen to go, in one step.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drag_does_not_outlive_its_view() {
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [0.0; 3])], WIDE) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let play = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::SHIFT;
    let header = h.state().first_tab_header(Tab::Scene).unwrap();
    let in_sight = |h: &Harness<'static, App>| h.query_by_label("View orientation").is_some();
    // How the view is hidden, and whether the button is let go there.
    for (played, let_go) in [(true, true), (false, true), (false, false)] {
        select(&mut h, &["a"]);
        let (from, way) = hold_up(&mut h, Modifiers::NONE);
        if played {
            h.key_press_modifiers(play, Key::P);
        } else {
            h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
        }
        h.run_steps(3);
        assert_eq!(h.state().game_view.play.is_some(), played);
        assert!(!in_sight(&h));
        // (With the keys' Ctrl the last of it was by steps.)
        let there = at(&h, "a");
        assert!(there.y > 0.1);
        h.hover_at(from + way * 70.0);
        h.run_steps(1);
        if let_go {
            h.drop_at(from + way * 70.0);
            h.run_steps(2);
        }
        if played {
            h.key_press(Key::Escape);
            h.run_steps(3);
            assert!(h.state().game_view.play.is_none());
        }
        if let_go {
            // A click on the tab: the button goes up over the header in the
            // very frame that draws the view again.
            h.hover_at(header);
            h.run_steps(1);
            h.drag_at(header);
            h.run_steps(1);
            h.drop_at(header);
        } else {
            h.state_mut().cmds.push(Cmd::FocusTab(Tab::Scene));
        }
        h.run_steps(3);
        assert!(in_sight(&h), "{played} {let_go}");
        assert!(!tools(&h).dragging(), "{played} {let_go}");
        for k in [80.0, 95.0] {
            h.hover_at(from + way * k);
            h.run_steps(1);
        }
        h.drop_at(from + way * 95.0);
        h.run_steps(3);
        assert_eq!(at(&h, "a"), there, "{played} {let_go}");
        assert_eq!(
            h.state().doc.selection(),
            [vec![0]],
            "nor another selection"
        );
        one_undo_step(&mut h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Another window takes the focus in the middle of a drag: it is over, in
/// one step, whether the button's end is ever told or not, and the next drag
/// is a step of its own.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drag_ends_with_the_windows_focus() {
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [0.0; 3])], WIDE) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    for told in [true, false] {
        select(&mut h, &["a"]);
        let (from, way) = hold_up(&mut h, Modifiers::NONE);
        h.event(egui::Event::WindowFocused(false));
        h.run_steps(1);
        let there = at(&h, "a");
        assert!(!tools(&h).dragging());
        if told {
            h.drop_at(from + way * 55.0);
        }
        h.run_steps(2);
        h.event(egui::Event::WindowFocused(true));
        for k in [80.0, 95.0] {
            h.hover_at(from + way * k);
            h.run_steps(1);
        }
        assert!(!tools(&h).dragging(), "nor begun again");
        assert_eq!(at(&h, "a"), there, "{told}");
        assert_eq!(h.state().doc.selection(), [vec![0]]);
        let one = h.state().doc.scene.clone();
        // The next one.
        let (from, way) = hold_up(&mut h, Modifiers::NONE);
        h.drop_at(from + way * 55.0);
        h.run_steps(3);
        assert!(at(&h, "a").y > there.y + 0.1);
        assert!(h.state_mut().doc.undo());
        assert!(h.state().doc.scene == one, "{told}: a step each");
        assert!(h.state_mut().doc.undo());
        assert!(h.state().doc.scene == before);
        assert!(!h.state().doc.can_undo());
        h.run_steps(3);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Hold what is at `from`, take it to `to`, and let another window take the
/// focus: the button is let go over there, which is `told` here or not. Then
/// back to the editor.
pub(crate) fn lose_the_focus_holding(
    h: &mut Harness<'static, App>,
    [from, to]: [Pos2; 2],
    told: bool,
) {
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(1);
    for t in [0.5, 1.0] {
        h.hover_at(from + (to - from) * t);
        h.run_steps(1);
    }
    h.event(egui::Event::WindowFocused(false));
    h.run_steps(1);
    if told {
        h.drop_at(to);
    }
    h.run_steps(2);
    h.event(egui::Event::WindowFocused(true));
    h.run_steps(2);
}

/// What an Inspector writes to its file when a drag stops, it writes when the
/// window's focus stops it: a sound's quality by its slider, a texture's
/// smallest PSNR by its number box.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_value_held_is_written_when_the_focus_goes() {
    let Some((mut h, _tmp, repo)) = editor(vec![], WIDE) else {
        return;
    };
    let photo = "sprites/selftest_photo_etc1";
    // (Two pulls add 12 dB: from 10 the picture's ETC1, 28.8 dB, still passes,
    // and no bake fails while the test runs.)
    let set = Cmd::SetTextureKey(photo.into(), "min_psnr", Some("10".into()));
    h.state_mut().cmds.push(set);
    h.run_steps(3);
    // (`sounds/x` is the table `[sounds.x]`.)
    let written = |asset: &str, key: &str| -> Option<f64> {
        let text = std::fs::read_to_string("assets/manifest.toml").unwrap();
        let head = format!("[{}]", asset.replace('/', "."));
        let table = text.lines().skip_while(|l| l.trim() != head).skip(1);
        table
            .take_while(|l| !l.starts_with('['))
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().parse().unwrap())
    };
    // (The line that says it is measuring moves what is under it.)
    let measured = |h: &mut Harness<'static, App>| {
        for _ in 0..600 {
            if h.query_all_by_label_contains("Measuring").count() == 0 {
                h.run_steps(8);
                if h.query_all_by_label_contains("Measuring").count() == 0 {
                    return;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            h.run_steps(1);
        }
        panic!("still measuring");
    };
    // What was written before reloads the project when its bake is done, at any
    // moment, and measures again: a press then may land beside the widget,
    // which has moved. It is made again, and only then.
    let hold = |h: &mut Harness<'static, App>,
                told: bool,
                drag: &dyn Fn(&Harness<'static, App>) -> [Pos2; 2],
                wrote: &dyn Fn() -> bool| {
        for _ in 0..5 {
            measured(h);
            let loaded = h.state().project.generation;
            let at = drag(h);
            lose_the_focus_holding(h, at, told);
            if wrote() || h.state().project.generation == loaded && drag(h) == at {
                break;
            }
        }
    };
    for told in [true, false] {
        let sound = "music/theme";
        let clear = Cmd::SetAudioKey(sound.into(), "quality", None);
        h.state_mut().cmds.push(clear);
        h.state_mut().inspect_focus = Some("audio".into());
        let sel = crate::app::AssetSel::Audio(sound.into());
        h.state_mut().cmds.push(Cmd::SelectAsset(sel));
        wait_for(&mut h, "the audio inspector", |a| {
            let now = a.audio.current.as_ref();
            now.is_some_and(|(_, i)| i.logical == sound && i.quality.is_none())
        });
        h.get_by_label("Vorbis quality").scroll_to_me();
        assert_eq!(written(sound, "quality"), None);
        let slide = |h: &Harness<'static, App>| {
            let slider = h.get_by_label("Vorbis quality").rect();
            [8.0, 60.0].map(|x| Pos2::new(slider.min.x + x, slider.center().y))
        };
        hold(&mut h, told, &slide, &|| {
            written(sound, "quality").is_some()
        });
        let quality = written(sound, "quality");
        assert!(quality.is_some_and(|q| q > 1.0), "{told}: {quality:?}");

        let before = written(photo, "min_psnr").unwrap();
        h.state_mut().inspect_focus = Some("texture".into());
        let sel = crate::app::AssetSel::Sprite(photo.into());
        h.state_mut().cmds.push(Cmd::SelectAsset(sel));
        wait_for(&mut h, "the texture inspector", |a| {
            let now = a.textures.current.as_ref();
            now.is_some_and(|(_, i, _)| i.logical == photo && i.settings.min_psnr == Some(before))
        });
        let shown = format!("{before:.1} dB");
        h.get_by_value(&shown).scroll_to_me();
        let pull = |h: &Harness<'static, App>| {
            let from = h.get_by_value(&shown).rect().center();
            [from, from + Vec2::new(60.0, 0.0)]
        };
        let wrote = || written(photo, "min_psnr") != Some(before);
        hold(&mut h, told, &pull, &wrote);
        let after = written(photo, "min_psnr").unwrap();
        assert!(after > before + 1.0, "{told}: {before} to {after}");
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// An asset held over the view when the focus goes is let go of, and not
/// added by the next click there.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_asset_held_is_dropped_nowhere_when_the_focus_goes() {
    let Some((mut h, _tmp, repo)) = editor(vec![], WIDE) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let view = proj(&h).project(Vec3::ZERO).unwrap();
    let tile = |h: &Harness<'static, App>| {
        let all = h.get_all_by_label("crate");
        all.last().unwrap().rect().center()
    };
    h.get_all_by_label("crate").last().unwrap().scroll_to_me();
    h.run_steps(8);
    // What a drop does, first.
    let from = tile(&h);
    drag(&mut h, &[from, from - Vec2::new(0.0, 30.0), view]);
    assert_eq!(h.state().doc.scene.entities.len(), 1, "added");
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);
    for told in [true, false] {
        let from = tile(&h);
        lose_the_focus_holding(&mut h, [from, view], told);
        assert!(!egui::DragAndDrop::has_any_payload(&h.ctx), "{told}");
        h.hover_at(view);
        h.run_steps(1);
        h.drag_at(view);
        h.run_steps(1);
        h.drop_at(view);
        h.run_steps(3);
        assert!(h.state().doc.scene == before, "{told}");
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The scene's file is written by another program in the middle of a drag.
/// Once the drag moved something the file is not loaded over it, and the
/// Console says so; before that it is, and the drag goes on only with an
/// entity that is still as it took it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scene_written_outside_in_the_middle_of_a_drag() {
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [0.0; 3])], WIDE) else {
        return;
    };
    let file = h.state().doc.path.clone();
    let before = h.state().doc.scene.clone();
    let outside = |change: &dyn Fn(&mut Scene)| {
        let mut scene = before.clone();
        change(&mut scene);
        std::fs::write(&file, scene.to_ron()).unwrap();
        scene
    };

    // Moved already: the drag is what stays.
    select(&mut h, &["a"]);
    let (from, way) = hold_up(&mut h, Modifiers::NONE);
    outside(&|s| s.entities.push(crate_at("new", [3.0, 0.0, 0.0])));
    wait_for(&mut h, "the warning", |a| a.log.counts().0 > 0);
    assert!(tools(&h).dragging(), "it goes on");
    let y = at(&h, "a").y;
    h.hover_at(from + way * 90.0);
    h.run_steps(1);
    assert!(at(&h, "a").y > y + 0.1);
    h.drop_at(from + way * 90.0);
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.entities.len(), 1, "not loaded");
    one_undo_step(&mut h, &before);
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);

    // Taken and not moved yet, back at its start: loaded. With the entity
    // as it was the drag goes on, on the scene there is now; with another
    // one in its place it is over.
    for goes_on in [true, false] {
        std::fs::write(&file, before.to_ron()).unwrap();
        h.run_steps(3);
        select(&mut h, &["a"]);
        let (from, way) = hold_up(&mut h, Modifiers::NONE);
        h.hover_at(from);
        h.run_steps(1);
        assert!(h.state().doc.scene == before && tools(&h).dragging());
        let now = outside(&|s| {
            if goes_on {
                s.entities.push(crate_at("another", [3.0, 0.0, 0.0]));
            } else {
                s.entities[0].transform.pos = [1.0, 0.0, 0.0];
            }
        });
        wait_for(&mut h, "the scene", |a| a.doc.scene != before);
        assert!(h.state().doc.scene == now);
        assert_eq!(tools(&h).dragging(), goes_on);
        for k in [20.0, 60.0] {
            h.hover_at(from + way * k);
            h.run_steps(1);
        }
        h.drop_at(from + way * 60.0);
        h.run_steps(3);
        if goes_on {
            assert!(at(&h, "a").y > 0.1);
            assert_eq!(h.state().doc.scene.entities[1..], now.entities[1..]);
            assert!(h.state_mut().doc.undo());
        }
        assert!(h.state().doc.scene == now, "{goes_on}: the drag's step");
        assert!(h.state_mut().doc.undo());
        assert!(h.state().doc.scene == before, "{goes_on}: the file's");
        h.run_steps(3);
        // (On disk again what the editor shows.)
        h.state_mut().cmds.push(Cmd::Save);
        h.run_steps(3);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Ctrl inverts the snapping of an axis with Shift held too: the two are the
/// surfaces' only for the handle that goes over them.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn ctrl_snaps_with_shift_too() {
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [0.0; 3])], WIDE) else {
        return;
    };
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    let steps = |y: f32| (y / 0.25 - (y / 0.25).round()).abs();
    for (keys, snaps) in [
        (Modifiers::NONE, false),
        (ctrl, true),
        (ctrl | Modifiers::SHIFT, true),
    ] {
        select(&mut h, &["a"]);
        let (from, way) = hold_up(&mut h, keys);
        let y = at(&h, "a").y;
        assert!(y > 0.2);
        assert_eq!(steps(y) < 1e-4, snaps, "{keys:?}: {y}");
        h.drop_at(from + way * 55.0);
        h.input_mut().modifiers = Modifiers::NONE;
        h.run_steps(3);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// While a clip plays the view is drawn again each frame, and the center of
/// the selection is not worked out again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scene_that_plays_keeps_its_center() {
    let mut robot = crate_at("a", [0.0; 3]);
    let model = robot.model.as_mut().unwrap();
    model.path = "models/robot".into();
    model.anim = Some(trino_scene::AnimComponent {
        clip: "walk".into(),
        speed: 1.0,
    });
    let Some((mut h, _tmp, repo)) = editor(vec![robot], WIDE) else {
        return;
    };
    select(&mut h, &["a"]);
    h.state_mut().scene_view.tools.pivot = Pivot::Center;
    h.state_mut().animate = true;
    h.run_steps(3);
    let (work, rev) = (tools(&h).work, h.state().view_input().rev);
    assert!(work.gathered > 0);
    h.run_steps(5);
    assert!(h.state().view_input().rev >= rev + 5, "it plays");
    assert_eq!(tools(&h).work, work);
    h.state_mut().doc.scene.entities[0].transform.pos[0] = 1.0;
    h.run_steps(3);
    let again = work.gathered * 2;
    assert_eq!(tools(&h).work.gathered, again, "once for an edit");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The view modes, from the toolbar and from the View menu: edges alone,
/// colliders alone (which are then what a click picks), and back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn wireframe_and_colliders_only() {
    let mut wall = Entity::new("wall").at([2.5, 1.0, 0.0]);
    wall.collider = Some(ColliderComponent {
        shape: ShapeDef::Box {
            size: [1.0, 2.0, 1.0],
        },
        ..Default::default()
    });
    let all = vec![crate_at("a", [-1.0, 0.0, 0.0]), wall];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    let p = proj(&h);
    let on_crate = p.project(Vec3::new(-1.0, 0.7, 0.0)).unwrap();
    let on_wall = p.project(Vec3::new(2.5, 1.3, 0.0)).unwrap();
    let pixel = |h: &mut Harness<'static, App>, at: Pos2| {
        h.hover_at(egui::pos2(5.0, 5.0));
        h.run_steps(4);
        let img = h.render().unwrap();
        *img.get_pixel(at.x as u32, at.y as u32)
    };
    let shaded = pixel(&mut h, on_crate);
    assert_eq!(h.state().scene_view.wire_lines, 0);

    click(&mut h, "View mode");
    click(&mut h, "Wireframe");
    assert_eq!(tools(&h).look, Look::Wireframe);
    let wire = pixel(&mut h, on_crate);
    assert_ne!(wire, shaded, "seen through");
    // A box: 12 edges and a diagonal a side.
    assert_eq!(h.state().scene_view.wire_lines, 18);
    evidence(&mut h, "tools-wireframe.png");
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    let pick = |h: &mut Harness<'static, App>, at: Pos2| {
        h.hover_at(at);
        h.run_steps(2);
        h.drag_at(at);
        h.run_steps(1);
        h.drop_at(at);
        h.run_steps(3);
        let doc = &h.state().doc;
        doc.sel
            .active()
            .as_ref()
            .map(|p| doc.scene.get(p).unwrap().name.clone())
    };
    assert_eq!(pick(&mut h, on_crate).as_deref(), Some("a"));

    click(&mut h, "View");
    // (The menu's own: the toolbar has one by the bare name.)
    click(&mut h, "View mode ⏵");
    click(&mut h, "Colliders only");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(tools(&h).look, Look::Colliders);
    evidence(&mut h, "tools-colliders-only.png");
    assert_eq!(pick(&mut h, on_wall).as_deref(), Some("wall"));
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    assert_eq!(pick(&mut h, on_crate), None, "there is no crate to see");
    let gone = pixel(&mut h, on_crate);
    assert_ne!(gone, shaded);

    click(&mut h, "View mode");
    click(&mut h, "Shaded");
    assert_eq!(pixel(&mut h, on_crate), shaded, "as it was");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// With no drag going on nothing is gathered, whatever is selected, and a
/// drag on an axis needs nothing of the rest of the scene either.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn no_drag_no_work() {
    let all = (0..40)
        .map(|i| {
            crate_at(
                &format!("e{i}"),
                [(i % 8) as f32 * 2.0 - 8.0, 0.0, (i / 8) as f32],
            )
        })
        .collect();
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    select(&mut h, &["e4"]);
    h.state_mut().scene_view.tools.surface = true;
    let (g, p) = (gizmo(&mut h), proj(&h));
    let along = |k: f32| {
        let v = g.origin + Vec3::new(0.0, g.len * k, 0.0);
        p.project(v).unwrap()
    };
    for i in 0..10 {
        h.hover_at(along(0.8) + Vec2::new(i as f32 * 9.0, 0.0));
        h.run_steps(1);
    }
    assert_eq!(tools(&h).work, Work::default());
    drag(&mut h, &[along(0.8), along(1.0), along(1.3)]);
    assert!(at(&h, "e4").y > 0.1);
    assert_eq!(tools(&h).work, Work::default());
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The tool in use is the one its keys say, and the toolbar keeps what it
/// has room for on a narrow window, the View menu the rest.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_narrow_view_has_the_toggles_in_the_menu() {
    let small = Vec2::new(960.0, 600.0);
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [0.0; 3])], small) else {
        return;
    };
    assert!(h.query_by_label("Snap to steps").is_some(), "always there");
    assert_eq!(h.state().scene_view.gizmo, GizmoMode::Translate);
    click(&mut h, "View");
    for label in [
        "Local axes (X)",
        "Pivot at the center (Z)",
        "Snap",
        "Snap settings",
        "View mode",
    ] {
        let found = h.query_all_by_label_contains(label).count();
        assert!(found > 0, "{label}");
    }
    no_errors(&h);
    leave_temp_project(&repo);
}
