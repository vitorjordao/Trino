//! Headless flows of paths (issue #338, ADR 0108): a `Path` gizmo closed and
//! smooth as the schema and the entity's own fields say, drawn in the Scene
//! view and measured in the Inspector. That the lines are the way a game goes
//! is `tools/prop_gizmo.rs`'s. With the helpers of [`crate::ui_tests`],
//! `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests -- --ignored --test-threads=1
//! ```

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_scene::Scene;

use crate::app::App;
use crate::gizmo::OrbitCam;
use crate::ui_tests::{
    click, evidence, leave_temp_project, prop_gizmo_lines, temp_project_app_with,
};
use crate::ui_tests_tools::{WIDE, no_errors, one_undo_step, select};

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
/// long along X. The gate's post is twice as long along Z in its prefab, which
/// also closes its path, and the gate stretches it along X.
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
    (name: "gate", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (2.0, 1.0, 1.0)),
     prefab: Some((path: "prefabs/gate", overrides: [
        (target: "post", props: [
            (key: "track", value: Vec3s([(0.0, 0.0, 0.0), (0.0, 0.0, 3.0), (4.0, 0.0, 3.0)])),
        ]),
    ]))),
])"#;

fn editor() -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = temp_project_app_with(WIDE, |_, to| {
        std::fs::write(to.join("scenes/showcase.scene.ron"), SCENE).unwrap();
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        std::fs::write(
            to.join("prefabs/gate.prefab.ron"),
            r#"(version: 8, root: (name: "gate", children: [(name: "post",
                transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 2.0)),
                props: Some((kind: "rail", fields: [
                    (key: "track", value: Vec3s([])),
                    (key: "loop", value: Bool(true)),
                ])))]))"#,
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
    assert!(scene(&h) == loaded && !h.state().doc.dirty(), "only shown");
    no_errors(&h);
    leave_temp_project(&repo);
}
