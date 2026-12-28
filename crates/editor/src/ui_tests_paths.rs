//! Headless flows of paths (issue #338, ADR 0108): a `Path` gizmo closed and
//! smooth as the schema and the entity's own fields say, drawn in the Scene
//! view and measured in the Inspector, its points moved, put in and taken out
//! with the Shape tool. That the lines are the way a game goes is
//! `tools/prop_gizmo.rs`'s, and the sums of the points `tools/points.rs`'s.
//! With the helpers of [`crate::ui_tests`],
//! `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests -- --ignored --test-threads=1
//! ```

use eframe::egui::accesskit::Role;
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_core::Vec3;
use trino_scene::{Entity, PropField, PropValue, Scene};

use crate::app::App;
use crate::gizmo::OrbitCam;
use crate::tools::prop_gizmo;
use crate::ui_tests::{
    click, evidence, find, leave_temp_project, prop_gizmo_lines, temp_project_app_with,
};
use crate::ui_tests_tools::{WIDE, drag, near, no_errors, one_undo_step, proj, select, tools};

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "patrol", fields: [
        (key: "stops", default: Vec3s([]), gizmo: Path(closed: "loop", smooth: "round")),
        (key: "loop", default: Bool(false)),
        (key: "round", default: Bool(false)),
    ]),
    (kind: "rail", fields: [
        (key: "track", default: Vec3s([]), gizmo: Path(scaled: true, closed: "loop")),
        (key: "loop", default: Bool(false)),
    ]),
])"#;

/// A right angle of 3 m and 4 m: closed, 12 m around. The cart's is twice as
/// long along X. The twins have two of a kind, the second closed, and so has
/// the pair's prefab, where the instance closes it (its last word on it). The
/// gate's post is twice as long along Z in its prefab, which also closes its
/// path, and the gate stretches it along X; the arch is a gate with a path of
/// its own. Under the frame, which is stretched too, the leaning one is turned.
/// All that is in the attic is hidden. The ordinary one's collider has its
/// center where its path begins.
const SCENE: &str = r#"(version: 11, name: "paths", entities: [
    (name: "guard", transform: (pos: (-1.0, 0.5, -1.0), rot: (0.0, 30.0, 0.0), scale: (2.0, 1.0, 1.0)),
     props: Some((kind: "patrol", fields: [
        (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 0.0, 4.0)])),
        (key: "loop", value: Bool(false)),
        (key: "round", value: Bool(false)),
    ]))),
    (name: "cart", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)),
     props: Some((kind: "rail", fields: [
        (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (1.5, 0.0, 0.0), (1.5, 0.0, 4.0)])),
        (key: "loop", value: Bool(true)),
    ]))),
    (name: "twins", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     blocks: [
        (kind: "patrol", fields: [
            (key: "stops", value: Vec3s([(-3.0, 0.0, 0.0), (-1.0, 0.0, 0.0)])),
        ]),
        (kind: "patrol", fields: [
            (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (2.0, 0.0, 0.0), (2.0, 0.0, -2.0)])),
            (key: "loop", value: Bool(true)),
        ]),
    ]),
    (name: "pair", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/pair", overrides: [
        (target: "", blocks: [(kind: "patrol", nth: 1, fields: [
            (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 0.0, -4.0)])),
            (key: "loop", value: Bool(false)),
            (key: "loop", value: Bool(true)),
        ])]),
    ]))),
    (name: "gate", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/gate", overrides: [
        (target: "post", props: [
            (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (0.0, 0.0, 3.0), (4.0, 0.0, 3.0)])),
        ]),
    ]))),
    (name: "arch", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/gate")),
     props: Some((kind: "rail", fields: [
        (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (1.5, 0.0, 0.0), (1.5, 0.0, 4.0)])),
        (key: "loop", value: Bool(true)),
    ]))),
    (name: "frame", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)), children: [
        (name: "leaning", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 45.0, 0.0), scale: (1.0, 1.0, 1.0)),
         props: Some((kind: "patrol", fields: [
            (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 0.0, 4.0)])),
            (key: "loop", value: Bool(true)),
        ]))),
    ]),
    (name: "attic", visible: false, transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)), children: [
        (name: "old-cart", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
         props: Some((kind: "rail", fields: [
            (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (1.5, 0.0, 0.0), (1.5, 0.0, 4.0)])),
            (key: "loop", value: Bool(true)),
        ]))),
        (name: "old-gate", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
         prefab: Some((path: "prefabs/gate", overrides: [
            (target: "post", transform: (scale: (1.0, 1.0, 3.0)), props: [
                (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (0.0, 0.0, 3.0), (4.0, 0.0, 3.0)])),
            ]),
        ]))),
    ]),
    (name: "ordinary", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     collider: Some((shape: Sphere(radius: 0.5))),
     props: Some((kind: "patrol", fields: [
        (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 0.0, 4.0)])),
    ]))),
])"#;

fn editor() -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = temp_project_app_with(WIDE, |_, to| {
        std::fs::write(to.join("scenes/showcase.scene.ron"), SCENE).unwrap();
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        std::fs::write(
            to.join("prefabs/gate.prefab.ron"),
            r#"(version: 8, root: (name: "gate", children: [
                (name: "side", children: [(name: "post")]),
                (name: "post",
                transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 2.0)),
                props: Some((kind: "rail", fields: [
                    (key: "track", value: Vec3s([])),
                    (key: "loop", value: Bool(true)),
                ])))]))"#,
        )
        .unwrap();
        std::fs::write(
            to.join("prefabs/pair.prefab.ron"),
            r#"(version: 11, root: (name: "pair", blocks: [
                (kind: "patrol", fields: [
                    (key: "stops", value: Vec3s([])), (key: "loop", value: Bool(false)),
                ]),
                (kind: "patrol", fields: [
                    (key: "stops", value: Vec3s([])), (key: "loop", value: Bool(false)),
                ]),
            ]))"#,
        )
        .unwrap();
    })?;
    h.state_mut().scene_view.cam = OrbitCam::default();
    h.run_steps(6);
    Some((h, tmp, repo))
}

fn scene(h: &Harness<'static, App>) -> Scene {
    h.state().doc.scene.clone()
}

/// The way changes with the entity's own fields, in the view and in the
/// lengths alike, one undo step each; looking at it writes nothing.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_path_closes_and_curves_as_its_entity_says() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    select(&mut h, &["guard"]);
    assert_eq!(prop_gizmo_lines(&h).len(), 2);
    // (In metres, whatever its entity's scale.)
    h.get_by_label("7.00 m");
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m");
    assert!(scene(&h) == loaded && !h.state().doc.dirty(), "only shown");

    click(&mut h, "Prop loop");
    h.run_steps(3);
    assert_eq!(prop_gizmo_lines(&h).len(), 3, "back to the first");
    h.get_by_label("12.00 m");
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m, 2\u{2013}0: 5.00 m");
    one_undo_step(&mut h, &loaded);

    click(&mut h, "Prop round");
    h.run_steps(3);
    let curve = prop_gizmo_lines(&h).len();
    assert!(curve > 3 * 8, "a curve of {curve} lines");
    assert!(h.query_by_label("12.00 m").is_none(), "longer than that");
    evidence(&mut h, "338-smooth-loop.png");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// A path that takes the entity's scale is measured with it: the entity's,
/// and a prefab's part's under its instance.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scaled_path_is_measured_in_the_world() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    select(&mut h, &["cart"]);
    assert_eq!(prop_gizmo_lines(&h).len(), 3);
    h.get_by_label("12.00 m");
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m, 2\u{2013}0: 5.00 m");

    select(&mut h, &["gate"]);
    assert_eq!(prop_gizmo_lines(&h).len(), 3);
    h.get_by_label_contains("More (1 own)").click_accesskit();
    h.run_steps(8);
    h.get_by_label("24.00 m");
    h.get_by_label("0\u{2013}1: 6.00 m, 1\u{2013}2: 8.00 m, 2\u{2013}0: 10.00 m");
    evidence(&mut h, "338-part.png");

    // Its own, and not where its parts are.
    select(&mut h, &["arch"]);
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m, 2\u{2013}0: 5.00 m");
    // Hidden, where they would be; the view has nothing of them.
    select(&mut h, &["old-cart"]);
    assert_eq!(prop_gizmo_lines(&h).len(), 0);
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m, 2\u{2013}0: 5.00 m");
    select(&mut h, &["old-gate"]);
    assert_eq!(prop_gizmo_lines(&h).len(), 0);
    // (Unfolded, as the gate's was.)
    h.get_by_label_contains("More (2 own)");
    h.get_by_label("0\u{2013}1: 9.00 m, 1\u{2013}2: 8.00 m, 2\u{2013}0: 12.04 m");
    assert!(scene(&h) == loaded && !h.state().doc.dirty(), "only shown");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Turned under a parent that is stretched, a path that takes no scale is as
/// long as it is drawn, which is not what its numbers say.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_path_under_a_stretched_parent_is_as_long_as_it_is_drawn() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    select(&mut h, &["leaning"]);
    // Its own X and Z, turned 45 degrees and then twice as long along X: of
    // length one again, and 53 degrees from each other.
    let (x, z) = (Vec3::new(2.0, 0.0, -1.0), Vec3::new(2.0, 0.0, 1.0));
    let x = x * (3.0 / 5.0_f32.sqrt());
    let corners = [Vec3::ZERO, x, x + z * (4.0 / 5.0_f32.sqrt())];
    let drawn = prop_gizmo_lines(&h);
    assert_eq!(drawn.len(), 3);
    for (i, line) in drawn.iter().enumerate() {
        for (is, k) in line.iter().zip([i, (i + 1) % 3]) {
            let at = px(&h, corners[k]);
            assert!((*is - at).length() < 1.0, "{i}: {is:?} {at:?}");
        }
    }
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m, 2\u{2013}0: 6.28 m");
    h.get_by_label("13.28 m");
    no_errors(&h);
    leave_temp_project(&repo);
}

const SHIFT: Modifiers = Modifiers::SHIFT;

fn ctrl() -> Modifiers {
    Modifiers::COMMAND | Modifiers::CTRL
}

fn entity<'a>(h: &'a Harness<'static, App>, name: &str) -> &'a Entity {
    let scene = &h.state().doc.scene;
    scene.get(&find(scene, name)).unwrap()
}

/// The points the field `key` has.
fn list(fields: &[PropField], key: &str) -> Vec<[f32; 3]> {
    match &fields.iter().find(|f| f.key == key).unwrap().value {
        PropValue::Vec3s(l) => l.clone(),
        other => panic!("{other:?}"),
    }
}

/// The points of a block of `name`, of its field with a path.
fn points(h: &Harness<'static, App>, name: &str, block: usize) -> Vec<[f32; 3]> {
    let p = entity(h, name).blocks().nth(block).unwrap();
    list(&p.fields, if p.kind == "rail" { "track" } else { "stops" })
}

/// Where the path of a block goes in the world: `t` into a segment.
fn on_path(h: &Harness<'static, App>, name: &str, block: usize, segment: usize, t: f32) -> Vec3 {
    let app = h.state();
    let item = app.resolved.items.iter().find(|i| i.name == name).unwrap();
    let p = item.blocks().nth(block).unwrap();
    let schema = app.lib.props_schema.as_ref().unwrap();
    let fields = &schema.kind(&p.kind).unwrap().fields;
    let gizmo = fields[0].gizmo.as_ref().unwrap();
    let values = list(&p.fields, &fields[0].key);
    let path = prop_gizmo::path(gizmo, &values, &p.fields, &item.matrix);
    path.point(segment, t).unwrap()
}

fn px(h: &Harness<'static, App>, at: Vec3) -> Pos2 {
    proj(h).project(at).unwrap()
}

/// Click at `at` with `keys` held.
fn click_with(h: &mut Harness<'static, App>, at: Pos2, keys: Modifiers) {
    h.input_mut().modifiers = keys;
    h.hover_at(at);
    h.run_steps(2);
    h.drag_at(at);
    h.run_steps(1);
    h.drop_at(at);
    h.run_steps(1);
    h.input_mut().modifiers = Modifiers::NONE;
    h.run_steps(3);
}

/// Delete goes down or up.
fn press(h: &mut Harness<'static, App>, pressed: bool) {
    h.event(Event::Key {
        key: Key::Delete,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
}

/// The Shape tool, on `name`.
fn shape(h: &mut Harness<'static, App>, name: &str) {
    select(h, &[name]);
    h.key_press(Key::T);
    h.run_steps(2);
}

/// After an edit of `name`: it is still the selection, and the edit was one
/// undo step, which is undone.
fn one_step(h: &mut Harness<'static, App>, name: &str, before: &Scene) {
    let doc = &h.state().doc;
    assert_eq!(doc.selection(), [find(&doc.scene, name)], "still selected");
    one_undo_step(h, before);
    assert!(h.state_mut().doc.undo());
    h.run_steps(3);
}

/// Acceptance of issue #338: a point is moved, one undo step; the way and its
/// lengths go with it; the magnet's steps apply; Esc puts it back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_point_is_moved_in_one_undo_step() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    shape(&mut h, "guard");
    assert!(scene(&h) == loaded, "only shown");
    let was = points(&h, "guard", 0);
    let from = on_path(&h, "guard", 0, 1, 0.0);
    // (The guard is turned 30 degrees: along its own X, out by a metre.)
    let out = (from - on_path(&h, "guard", 0, 0, 0.0)).normalized();
    let to = px(&h, from + out);
    let p = px(&h, from);
    drag(&mut h, &[p, p + (to - p) * 0.4, to]);
    let now = points(&h, "guard", 0);
    assert_eq!((now[0], now[2]), (was[0], was[2]), "the others stay");
    let at = px(&h, on_path(&h, "guard", 0, 1, 0.0));
    assert!((at - to).length() < 1.0, "{at:?} {to:?}");
    assert!(h.query_by_label("7.00 m").is_none(), "measured again");
    evidence(&mut h, "338-moved.png");
    one_step(&mut h, "guard", &loaded);
    h.get_by_label("7.00 m");

    // With Ctrl, by the magnet's steps along the axes of its space.
    h.input_mut().modifiers = ctrl();
    drag(&mut h, &[p, p + (to - p) * 0.4, to]);
    h.input_mut().modifiers = Modifiers::NONE;
    h.run_steps(2);
    let now = points(&h, "guard", 0);
    let step = tools(&h).steps().length;
    for (now, was) in now[1].iter().zip(was[1]) {
        let steps = (now - was) / step;
        assert!((steps - steps.round()).abs() < 1e-3, "{now} from {was}");
    }
    assert!(now[1] != was[1] && now.len() == 3, "a drag, and no click");
    one_step(&mut h, "guard", &loaded);

    // Esc, with the button down: the file's points, and nothing to undo.
    h.hover_at(p);
    h.run_steps(2);
    h.drag_at(p);
    h.run_steps(1);
    h.hover_at(to);
    h.run_steps(2);
    assert!(tools(&h).dragging() && points(&h, "guard", 0) != was);
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(scene(&h) == loaded && !tools(&h).dragging());
    h.drop_at(to);
    h.run_steps(3);
    assert!(scene(&h) == loaded && !h.state().doc.can_undo());
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Acceptance of issue #338: a point is put in on a segment with Shift, by a
/// click or by a drag that takes it along, one undo step; on a curve too, and
/// on the way back to the first point.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_point_is_put_in_in_one_undo_step() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    shape(&mut h, "guard");
    let was = points(&h, "guard", 0);
    let middle = on_path(&h, "guard", 0, 1, 0.5);
    let p = px(&h, middle);

    // What a click does there is said first.
    h.input_mut().modifiers = SHIFT;
    h.hover_at(p);
    h.run_steps(3);
    evidence(&mut h, "338-add.png");
    assert!(scene(&h) == loaded, "only said");
    click_with(&mut h, p, SHIFT);
    let now = points(&h, "guard", 0);
    assert_eq!((now.len(), &now[..2], now[3]), (4, &was[..2], was[2]));
    let at = on_path(&h, "guard", 0, 2, 0.0);
    assert!(near(at, middle) || (px(&h, at) - p).length() < 1.0);
    h.get_by_label("7.00 m");
    one_step(&mut h, "guard", &loaded);

    let to = p + Vec2::new(40.0, 30.0);
    h.input_mut().modifiers = SHIFT;
    drag(&mut h, &[p, p + Vec2::new(16.0, 12.0), to]);
    h.input_mut().modifiers = Modifiers::NONE;
    h.run_steps(2);
    let now = points(&h, "guard", 0);
    assert_eq!((now.len(), &now[..2], now[3]), (4, &was[..2], was[2]));
    let at = px(&h, on_path(&h, "guard", 0, 2, 0.0));
    assert!((at - to).length() < 1.5, "{at:?} {to:?}");
    evidence(&mut h, "338-added.png");
    one_step(&mut h, "guard", &loaded);

    // Closed and smooth: on the curve that goes back to the first point.
    click(&mut h, "Prop loop");
    click(&mut h, "Prop round");
    h.run_steps(3);
    let before = scene(&h);
    let middle = on_path(&h, "guard", 0, 2, 0.5);
    let p = px(&h, middle);
    click_with(&mut h, p, SHIFT);
    let now = points(&h, "guard", 0);
    assert_eq!((now.len(), &now[..3]), (4, &was[..]), "at the end");
    let at = px(&h, on_path(&h, "guard", 0, 3, 0.0));
    assert!((at - p).length() < 1.0, "{at:?} {p:?}");
    let after = scene(&h);
    assert!(h.state_mut().doc.undo());
    assert!(scene(&h) == before && after != before, "one step");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Acceptance of issue #338: a point is taken out with Ctrl + click, or with
/// Delete over it, one undo step. Delete held on is not the entity's then;
/// with the mouse on no point it is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_point_is_deleted_in_one_undo_step() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    shape(&mut h, "guard");
    let was = points(&h, "guard", 0);
    let p = px(&h, on_path(&h, "guard", 0, 1, 0.0));
    h.input_mut().modifiers = ctrl();
    h.hover_at(p);
    h.run_steps(3);
    evidence(&mut h, "338-delete.png");
    assert!(scene(&h) == loaded, "only said");
    click_with(&mut h, p, ctrl());
    assert_eq!(points(&h, "guard", 0), [was[0], was[2]]);
    h.get_by_label("5.00 m");
    one_step(&mut h, "guard", &loaded);

    // Ctrl + Shift is the surface snap, and deletes nothing.
    click_with(&mut h, p, ctrl() | SHIFT);
    assert!(scene(&h) == loaded);

    // Delete is a text field's while one has the keys.
    h.get_by(|n| n.role() == Role::TextInput && n.value().as_deref() == Some("guard"))
        .focus();
    h.run_steps(2);
    h.hover_at(p);
    h.run_steps(2);
    press(&mut h, true);
    press(&mut h, false);
    assert!(scene(&h) == loaded);
    h.key_press(Key::Escape);
    h.run_steps(2);

    shape(&mut h, "guard");
    h.hover_at(p);
    h.run_steps(2);
    // (Down again without having been up: the key's own repeats.)
    for _ in 0..4 {
        press(&mut h, true);
    }
    press(&mut h, false);
    assert_eq!(points(&h, "guard", 0), [was[0], was[2]]);
    // Pressed again where the mouse still is, or about: nothing.
    for by in [Vec2::ZERO, Vec2::new(1.0, 2.0)] {
        h.hover_at(p + by);
        h.run_steps(2);
        press(&mut h, true);
        press(&mut h, false);
        assert_eq!(points(&h, "guard", 0), [was[0], was[2]]);
    }
    one_step(&mut h, "guard", &loaded);
    press(&mut h, true);
    press(&mut h, false);
    assert!(scene(&h) == loaded, "nor the point that is there again");
    // Until a click, of any button.
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Middle,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(2);
    }
    press(&mut h, true);
    press(&mut h, false);
    assert_eq!(points(&h, "guard", 0), [was[0], was[2]]);
    one_step(&mut h, "guard", &loaded);

    // Or until the mouse is elsewhere: it is the entity's again.
    h.hover_at(p + Vec2::new(0.0, -60.0));
    h.run_steps(2);
    press(&mut h, true);
    press(&mut h, false);
    let left: Vec<&str> = loaded.entities[1..]
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    let now = scene(&h);
    let now: Vec<&str> = now.entities.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(now, left, "the entity's");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Where an entity's path begins at its collider's center, as most do, the
/// point is meant: Delete there took the whole entity.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_point_at_its_colliders_center_is_the_one_taken() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    shape(&mut h, "ordinary");
    let was = points(&h, "ordinary", 0);
    let p = px(&h, on_path(&h, "ordinary", 0, 0, 0.0));
    h.hover_at(p);
    h.run_steps(2);
    press(&mut h, true);
    press(&mut h, false);
    assert_eq!(points(&h, "ordinary", 0), was[1..]);
    evidence(&mut h, "338-at-the-center.png");
    one_step(&mut h, "ordinary", &loaded);
    click_with(&mut h, p, ctrl());
    assert_eq!(points(&h, "ordinary", 0), was[1..]);
    one_step(&mut h, "ordinary", &loaded);

    let to = p + Vec2::new(-40.0, 30.0);
    drag(&mut h, &[p, p + (to - p) * 0.4, to]);
    let now = points(&h, "ordinary", 0);
    assert!(now[0] != was[0] && now[1..] == was[1..]);
    let collider = entity_of(&loaded, "ordinary").collider;
    assert_eq!(entity(&h, "ordinary").collider, collider);
    // The center has its dot now.
    drag(&mut h, &[p, p + (to - p) * 0.4, to]);
    assert_eq!(points(&h, "ordinary", 0), now);
    assert!(entity(&h, "ordinary").collider != collider);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The points of a second block of one kind, and of a prefab's part as its
/// instance has them, are changed where they are written.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_blocks_and_a_parts_points_are_changed_where_they_are() {
    let Some((mut h, _tmp, repo)) = editor() else {
        return;
    };
    let loaded = scene(&h);
    shape(&mut h, "twins");
    assert_eq!(prop_gizmo_lines(&h).len(), 1 + 3);
    h.get_by_label("2.00 m");
    h.get_by_label("0\u{2013}1: 2.00 m, 1\u{2013}2: 2.00 m, 2\u{2013}0: 2.83 m");
    let was = points(&h, "twins", 1);
    // Its last segment, which only the closed one of the two has.
    let p = px(&h, on_path(&h, "twins", 1, 2, 0.5));
    click_with(&mut h, p, SHIFT);
    assert_eq!(points(&h, "twins", 0), points_of(&loaded, "twins", 0));
    let now = points(&h, "twins", 1);
    assert_eq!((now.len(), &now[..3]), (4, &was[..]));
    evidence(&mut h, "338-second-block.png");
    one_step(&mut h, "twins", &loaded);
    let p = px(&h, on_path(&h, "twins", 1, 1, 0.0));
    click_with(&mut h, p, ctrl());
    assert_eq!(points(&h, "twins", 0), points_of(&loaded, "twins", 0));
    assert_eq!(points(&h, "twins", 1), [was[0], was[2]]);
    one_step(&mut h, "twins", &loaded);

    shape(&mut h, "gate");
    let own = |h: &Harness<'static, App>| {
        let instance = entity(h, "gate").prefab.clone().unwrap();
        list(&instance.overrides[0].props, "track")
    };
    let was = own(&h);
    // (Twice as long along Z in the prefab, and along X in the scene.)
    let p = px(&h, Vec3::new(4.0, 0.0, 6.0));
    click_with(&mut h, p, SHIFT);
    let now = own(&h);
    assert_eq!((now.len(), &now[..2], now[3]), (4, &was[..2], was[2]));
    let [x, y, z] = now[2];
    assert!((x - 2.0).abs() < 0.02 && y == 0.0 && (z - 3.0).abs() < 1e-3);
    one_step(&mut h, "gate", &loaded);

    // The instance's own points and its own `loop`, both of the second block.
    shape(&mut h, "pair");
    assert_eq!(prop_gizmo_lines(&h).len(), 3);
    h.get_by_label_contains("More (").click_accesskit();
    h.run_steps(8);
    h.get_by_label("0\u{2013}1: 3.00 m, 1\u{2013}2: 4.00 m, 2\u{2013}0: 5.00 m");
    let p = px(&h, on_path(&h, "pair/pair", 1, 1, 0.0));
    click_with(&mut h, p, ctrl());
    let mut want = entity_of(&loaded, "pair");
    let o = &mut want.prefab.as_mut().unwrap().overrides[0];
    let left = vec![[0.0; 3], [3.0, 0.0, -4.0]];
    o.blocks[0].fields[0].value = PropValue::Vec3s(left);
    assert_eq!(*entity(&h, "pair"), want);
    one_step(&mut h, "pair", &loaded);
    no_errors(&h);
    leave_temp_project(&repo);
}

fn entity_of(scene: &Scene, name: &str) -> Entity {
    scene.get(&find(scene, name)).unwrap().clone()
}

fn points_of(scene: &Scene, name: &str, block: usize) -> Vec<[f32; 3]> {
    let e = entity_of(scene, name);
    list(&e.blocks().nth(block).unwrap().fields, "stops")
}

/// After a point is taken out, by Delete or by Ctrl + click, Delete is nobody's
/// while the mouse is about there: the entity would be the next.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn after_a_point_delete_does_not_take_the_entity() {
    for by_key in [true, false] {
        let Some((mut h, _tmp, repo)) = editor() else {
            return;
        };
        let loaded = scene(&h);
        shape(&mut h, "guard");
        let p = px(&h, on_path(&h, "guard", 0, 1, 0.0));
        h.hover_at(p);
        h.run_steps(2);
        if by_key {
            // Held down while the mouse goes away: nothing more.
            press(&mut h, true);
            assert_eq!(points(&h, "guard", 0).len(), 2);
            h.hover_at(p + Vec2::new(0.0, -60.0));
            h.run_steps(2);
            for _ in 0..3 {
                press(&mut h, true);
            }
            press(&mut h, false);
            assert_eq!(scene(&h).entities.len(), loaded.entities.len());
            one_step(&mut h, "guard", &loaded);
            h.hover_at(p);
            h.run_steps(2);
            press(&mut h, true);
            press(&mut h, false);
        } else {
            // (`click_with` takes the mouse away after it: here it stays.)
            h.input_mut().modifiers = ctrl();
            for pressed in [true, false] {
                h.event(Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: ctrl(),
                });
                h.run_steps(1);
            }
            h.input_mut().modifiers = Modifiers::NONE;
            h.run_steps(3);
        }
        assert_eq!(points(&h, "guard", 0).len(), 2, "{by_key}");
        for (off, entities) in [(0.0, 0), (3.0, 0), (7.0, 0), (10.0, 1)] {
            h.hover_at(p + Vec2::new(0.0, -off));
            h.run_steps(2);
            press(&mut h, true);
            press(&mut h, false);
            let gone = loaded.entities.len() - scene(&h).entities.len();
            assert_eq!(gone, entities, "{by_key}, {off} px away");
        }
        no_errors(&h);
        leave_temp_project(&repo);
    }
}

/// A hidden instance's part, under a root and a parent part with places of
/// their own and with one itself, is measured as when it is shown.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_hidden_part_is_measured_where_it_would_be() {
    let one = |name: &str, visible: bool| {
        format!(
            r#"(name: "{name}", visible: {visible},
                transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)),
                prefab: Some((path: "prefabs/deep", overrides: [(target: "side/post", props: [
                    (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (0.0, 0.0, 1.0), (2.0, 0.0, 1.0)])),
                ])])))"#
        )
    };
    let (seen, unseen) = (one("seen", true), one("unseen", false));
    let text = format!(r#"(version: 11, name: "deep", entities: [{seen}, {unseen}])"#);
    let prefab = r#"(version: 8, root: (name: "deep",
        transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 3.0)), children: [
            (name: "side",
            transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 2.0)), children: [
                (name: "post",
                transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.5, 1.0, 1.0)),
                props: Some((kind: "rail", fields: [
                    (key: "track", value: Vec3s([])), (key: "loop", value: Bool(true)),
                ])))])]))"#;
    let Some((mut h, _tmp, repo)) = temp_project_app_with(WIDE, |_, to| {
        std::fs::write(to.join("scenes/showcase.scene.ron"), &text).unwrap();
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        std::fs::write(to.join("prefabs/deep.prefab.ron"), prefab).unwrap();
    }) else {
        return;
    };
    h.state_mut().scene_view.cam = OrbitCam::default();
    h.run_steps(6);
    let says = "0\u{2013}1: 6.00 m, 1\u{2013}2: 6.00 m, 2\u{2013}0: 8.49 m";
    select(&mut h, &["seen"]);
    h.get_by_label_contains("More (1 own)").click_accesskit();
    h.run_steps(8);
    h.get_by_label(says);
    select(&mut h, &["unseen"]);
    h.run_steps(4);
    h.get_by_label(says);
    no_errors(&h);
    leave_temp_project(&repo);
}
