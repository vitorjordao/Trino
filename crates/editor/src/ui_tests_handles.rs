//! Headless flows of the Shape tool (issue #331, ADR 0102): the dots on
//! colliders, on a project's props, on lights and on the sun. Each is dragged
//! with the mouse from where the scene's numbers put it; the file then says
//! what the Inspector's own fields show, and one undo puts it back. The sums
//! are in `tools/`'s own tests. With the helpers of [`crate::ui_tests`] and
//! [`crate::ui_tests_tools`], `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests -- --ignored --test-threads=1
//! ```

use eframe::egui::accesskit::Role;
use eframe::egui::{self, Key, Modifiers, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use trino_core::Vec3;
use trino_scene::{
    ColliderComponent, Entity, LightComponent, LightKindDef, PrefabInstance, PropField, PropValue,
    PropsComponent, Scene, ShapeDef,
};

use crate::app::{App, Cmd, Tab};
use crate::gizmo::{OrbitCam, axis_view};
use crate::tools::gizmo::GizmoMode;
use crate::tools::knobs::{SUN_PX, sun_angles};
use crate::tools::turn;
use crate::ui_tests::{click, evidence, find, leave_temp_project, temp_project_app_with};
use crate::ui_tests_tools::{
    WIDE, crate_at, drag, hold_up, near, no_errors, one_undo_step, proj, select, tools,
};

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "guard", fields: [
        (key: "sight", default: F32(1.0), min: 0.5, max: 2.0, unit: "m",
         gizmo: Sphere(offset: "eyes", color: (255, 120, 60), label: "Sees you")),
        (key: "eyes", default: Vec3((0.0, 1.0, 0.0))),
        (key: "area", default: Vec3((1.0, 1.0, 1.0)), min: 0.0, gizmo: Box),
        (key: "post", default: Vec3((0.0, 0.0, 0.0)), gizmo: Point(arrow: true)),
    ]),
])"#;

type Editor = (Harness<'static, App>, tempfile::TempDir, std::path::PathBuf);

/// The editor on `entities` with the Shape tool, the project having
/// [`SCHEMA`] and the prefab `prefabs/tower`.
fn editor(entities: Vec<Entity>) -> Option<Editor> {
    let mut scene = Scene::new("handles");
    scene.entities = entities;
    let text = scene.to_ron();
    let (mut h, tmp, repo) = temp_project_app_with(WIDE, move |_, to| {
        std::fs::write(to.join("scenes/showcase.scene.ron"), text).unwrap();
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        std::fs::write(
            to.join("prefabs/tower.prefab.ron"),
            r#"(version: 8, root: (name: "tower", children: [(name: "eye",
                transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                collider: Some((shape: Sphere(radius: 0.5))),
                props: Some((kind: "guard", fields: [(key: "sight", value: F32(1.0))])))]))"#,
        )
        .unwrap();
    })?;
    h.state_mut().scene_view.cam = OrbitCam::default();
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(6);
    h.key_press(Key::T);
    h.run_steps(2);
    assert_eq!(h.state().scene_view.gizmo, GizmoMode::Shape, "T");
    Some((h, tmp, repo))
}

/// The numbers of the Inspector's first row called `caption`, left to right,
/// as a screen reader is told them.
fn shown(h: &Harness<'static, App>, caption: &str) -> Vec<f64> {
    let rows = all_shown(h, caption);
    let first = rows.into_iter().next();
    first.unwrap_or_else(|| panic!("no row `{caption}` with numbers in the Inspector"))
}

/// The same of every row called so, from the top: a block's under another's.
/// One that is not its default has a button for a caption, which says so.
fn all_shown(h: &Harness<'static, App>, caption: &str) -> Vec<Vec<f64>> {
    let changed = format!("{caption}: Changed ");
    let plain = h.query_all_by_label(caption);
    let marked = h.query_all_by_label_contains(&changed);
    let mut rows: Vec<_> = plain.chain(marked).map(|n| n.rect()).collect();
    rows.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
    let mut out = Vec::new();
    for row in rows {
        let mut found: Vec<(f32, f64)> = h
            .query_all_by_role(Role::SpinButton)
            .filter(|n| (n.rect().center().y - row.center().y).abs() < 6.0)
            .filter(|n| n.rect().min.x > row.min.x)
            .filter_map(|n| Some((n.rect().min.x, n.accesskit_node().numeric_value()?)))
            .collect();
        if !found.is_empty() {
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            out.push(found.into_iter().map(|f| f.1).collect());
        }
    }
    out
}

fn px(h: &Harness<'static, App>, at: Vec3) -> Pos2 {
    proj(h).project(at).unwrap()
}

fn entity<'a>(h: &'a Harness<'static, App>, name: &str) -> &'a Entity {
    let scene = &h.state().doc.scene;
    scene.get(&find(scene, name)).unwrap()
}

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn close(a: &[f64], b: &[f64], by: f64) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < by)
}

/// One dot: whose, where the scene's numbers put it, where it goes, and the
/// Inspector's rows that change with the numbers they come to.
struct Case {
    of: &'static str,
    dot: Vec3,
    to: Vec3,
    rows: &'static [&'static str],
    want: &'static [f64],
    file: fn(&Entity) -> Vec<f32>,
}

/// Drag the dot of `case`: the file, the Inspector and the undo.
fn check(h: &mut Harness<'static, App>, case: &Case) {
    check_by(h, case, 0.02);
}

/// The same, the numbers wanted to within `off`.
fn check_by(h: &mut Harness<'static, App>, case: &Case, off: f64) {
    let what = format!("{} of {}", case.rows.join(", "), case.of);
    select(h, &[case.of]);
    let numbers = |h: &Harness<'static, App>| {
        let rows: Vec<f64> = case.rows.iter().flat_map(|r| shown(h, r)).collect();
        let file = (case.file)(entity(h, case.of));
        let file: Vec<f64> = file.into_iter().map(f64::from).collect();
        assert!(close(&rows, &file, 1e-6), "{what}: {rows:?} {file:?}");
        file
    };
    let was = numbers(h);
    let before = h.state().doc.scene.clone();
    let (from, to) = (px(h, case.dot), px(h, case.to));
    drag(h, &[from, from + (to - from) * 0.4, to]);
    let now = numbers(h);
    let want = case.want;
    assert!(
        close(&now, want, off),
        "{what}: {now:?} for {want:?}, {from:?} to {to:?}"
    );
    assert!(!close(&now, &was, off), "{what} changed");
    let doc = &h.state().doc;
    assert_eq!(doc.selection(), [find(&doc.scene, case.of)], "{what}");
    one_undo_step(h, &before);
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);
}

fn collides(name: &str, x: f32, shape: ShapeDef, offset: [f32; 3]) -> Entity {
    let mut e = Entity::new(name).at([x, 0.0, 0.0]);
    e.collider = Some(ColliderComponent {
        shape,
        offset,
        ..Default::default()
    });
    e
}

fn collider(e: &Entity) -> &ColliderComponent {
    e.collider.as_ref().unwrap()
}

/// The collider's three shapes with numbers, and its offset.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_colliders_dots_change_what_the_inspector_shows() {
    let mut turned = collides(
        "box",
        -2.0,
        ShapeDef::Box {
            size: [1.0, 1.0, 0.5],
        },
        [0.0, 0.5, 0.0],
    );
    // (Its X is the world's -Z, two metres to the unit.)
    turned.transform.rot = [0.0, 90.0, 0.0];
    turned.transform.scale = [2.0, 1.0, 1.0];
    let round = ShapeDef::Capsule {
        radius: 0.4,
        height: 1.6,
    };
    let mut model = crate_at("model", [3.5, 0.0, 0.0]);
    model.collider = Some(ColliderComponent::default());
    let Some((mut h, _tmp, repo)) = editor(vec![
        turned,
        collides(
            "ball",
            0.0,
            ShapeDef::Sphere { radius: 0.6 },
            [0.0, 0.6, 0.0],
        ),
        collides("capsule", 1.8, round, [0.0, 0.8, 0.0]),
        model,
    ]) else {
        return;
    };
    fn size_and_offset(e: &Entity) -> Vec<f32> {
        let ShapeDef::Box { size } = collider(e).shape else {
            panic!()
        };
        [size, collider(e).offset].concat()
    }
    let radius = |e: &Entity| match collider(e).shape {
        ShapeDef::Sphere { radius } | ShapeDef::Capsule { radius, .. } => vec![radius],
        _ => panic!(),
    };
    let height = |e: &Entity| match collider(e).shape {
        ShapeDef::Capsule { height, .. } => [&[height], &collider(e).offset[..]].concat(),
        _ => panic!(),
    };
    let offset = |e: &Entity| collider(e).offset.to_vec();
    for case in [
        // The face at the world's -Z: half a metre out is a quarter unit.
        Case {
            of: "box",
            dot: v(-2.0, 0.5, -1.0),
            to: v(-2.0, 0.5, -1.5),
            rows: &["Size", "Offset"],
            want: &[1.25, 1.0, 0.5, 0.125, 0.5, 0.0],
            file: size_and_offset,
        },
        // The top one, down.
        Case {
            of: "box",
            dot: v(-2.0, 1.0, 0.0),
            to: v(-2.0, 0.7, 0.0),
            rows: &["Size", "Offset"],
            want: &[1.0, 0.7, 0.5, 0.0, 0.35, 0.0],
            file: size_and_offset,
        },
        Case {
            of: "ball",
            dot: v(0.6, 0.6, 0.0),
            to: v(0.9, 0.6, 0.0),
            rows: &["Radius"],
            want: &[0.9],
            file: radius,
        },
        Case {
            of: "capsule",
            dot: v(1.4, 0.8, 0.0),
            to: v(1.55, 0.8, 0.0),
            rows: &["Radius"],
            want: &[0.25],
            file: radius,
        },
        Case {
            of: "capsule",
            dot: v(1.8, 1.6, 0.0),
            to: v(1.8, 2.0, 0.0),
            rows: &["Height", "Offset"],
            want: &[2.0, 0.0, 1.0, 0.0],
            file: height,
        },
    ] {
        check(&mut h, &case);
    }
    // The middle: over the view's plane; the model's box has only that one.
    for (of, dot) in [("ball", v(0.0, 0.6, 0.0)), ("model", v(3.5, 0.5, 0.0))] {
        let f = proj(&h).forward();
        let (side, _) = crate::tools::knobs::across(f);
        let by = side * 0.5;
        select(&mut h, &[of]);
        let was = offset(entity(&h, of));
        let before = h.state().doc.scene.clone();
        let to = px(&h, dot + by);
        let from = px(&h, dot);
        drag(&mut h, &[from, from + (to - from) * 0.4, to]);
        let now = offset(entity(&h, of));
        let gone = v(now[0] - was[0], now[1] - was[1], now[2] - was[2]);
        let off = gone - by;
        assert!(off.dot(off).sqrt() < 0.02, "{of}: {gone:?} {by:?}");
        let rows = shown(&h, "Offset");
        let file: Vec<f64> = now.iter().map(|v| f64::from(*v)).collect();
        assert!(close(&rows, &file, 1e-6), "{rows:?} {file:?}");
        one_undo_step(&mut h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    }
    select(&mut h, &["box"]);
    evidence(&mut h, "handles-collider.png");
    no_errors(&h);
    leave_temp_project(&repo);
}

fn prop(e: &Entity, key: &str) -> Vec<f32> {
    match e.props.as_ref().unwrap().get(key).unwrap() {
        PropValue::F32(r) => vec![*r],
        PropValue::Vec3(p) => p.to_vec(),
        other => panic!("{other:?}"),
    }
}

/// A schema's sphere, box and point, held to the field's limits; and an
/// instance's own value, not its prefab's.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_schemas_gizmos_change_what_the_inspector_shows() {
    let guard = |name: &str, x: f32, fields: Vec<PropField>| {
        let mut e = Entity::new(name).at([x, 0.0, 0.0]);
        // (A gizmo is in metres: the scale changes nothing.)
        e.transform.scale = [0.5, 2.0, 1.0];
        e.props = Some(PropsComponent {
            kind: "guard".into(),
            enabled: true,
            fields,
        });
        e
    };
    let mut post = Entity::new("tower").at([2.5, 0.0, 0.0]);
    let mut instance = PrefabInstance::new("prefabs/tower");
    instance.overrides = vec![trino_scene::Override {
        target: "eye".into(),
        props: vec![PropField::new("sight", PropValue::F32(0.75))],
        ..Default::default()
    }];
    post.prefab = Some(instance);
    let Some((mut h, _tmp, repo)) = editor(vec![
        guard(
            "ball",
            -2.5,
            vec![
                PropField::new("sight", PropValue::F32(1.0)),
                PropField::new("eyes", PropValue::Vec3([0.0, 1.0, 0.0])),
            ],
        ),
        guard(
            "area",
            0.0,
            vec![PropField::new("area", PropValue::Vec3([1.0, 1.0, 1.0]))],
        ),
        guard(
            "point",
            0.0,
            vec![PropField::new("post", PropValue::Vec3([1.0, 0.5, 0.0]))],
        ),
        post,
    ]) else {
        return;
    };
    for case in [
        Case {
            of: "ball",
            dot: v(-1.5, 1.0, 0.0),
            to: v(-1.1, 1.0, 0.0),
            rows: &["sight"],
            want: &[1.4],
            file: |e| prop(e, "sight"),
        },
        // No further than the schema says.
        Case {
            of: "ball",
            dot: v(-1.5, 1.0, 0.0),
            to: v(1.5, 1.0, 0.0),
            rows: &["sight"],
            want: &[2.0],
            file: |e| prop(e, "sight"),
        },
        // Without an offset in the schema both faces go.
        Case {
            of: "area",
            dot: v(0.5, 0.0, 0.0),
            to: v(0.8, 0.0, 0.0),
            rows: &["area"],
            want: &[1.6, 1.0, 1.0],
            file: |e| prop(e, "area"),
        },
        // An instance's part is a metre up; the row is the part's own.
        Case {
            of: "tower",
            dot: v(3.25, 1.0, 0.0),
            to: v(3.75, 1.0, 0.0),
            rows: &[],
            want: &[1.25],
            file: |e| match &e.prefab.as_ref().unwrap().overrides[0].props[..] {
                [
                    PropField {
                        value: PropValue::F32(r),
                        ..
                    },
                ] => vec![*r],
                other => panic!("{other:?}"),
            },
        },
    ] {
        if case.rows.is_empty() {
            check_part(&mut h, &case);
        } else {
            check(&mut h, &case);
        }
    }
    // The two that go over the view's plane: the offset and the point.
    for (of, key, dot) in [
        ("ball", "eyes", v(-2.5, 1.0, 0.0)),
        ("point", "post", v(1.0, 0.5, 0.0)),
    ] {
        select(&mut h, &[of]);
        let (side, _) = crate::tools::knobs::across(proj(&h).forward());
        let by = side * 0.4;
        let was = prop(entity(&h, of), key);
        let before = h.state().doc.scene.clone();
        let (from, to) = (px(&h, dot), px(&h, dot + by));
        drag(&mut h, &[from, from + (to - from) * 0.4, to]);
        let now = prop(entity(&h, of), key);
        let gone = v(now[0] - was[0], now[1] - was[1], now[2] - was[2]);
        assert!(near(gone * 0.1, by * 0.1), "{key}: {gone:?} {by:?}");
        let file: Vec<f64> = now.iter().map(|v| f64::from(*v)).collect();
        let rows = shown(&h, key);
        assert!(close(&rows, &file, 1e-6), "{rows:?} {file:?}");
        one_undo_step(&mut h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    }
    select(&mut h, &["ball"]);
    evidence(&mut h, "handles-prop.png");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// [`check`] for a part of an instance, whose fields are folded away: its
/// value is the one the Inspector names after the field.
fn check_part(h: &mut Harness<'static, App>, case: &Case) {
    select(h, &[case.of]);
    let nodes: Vec<_> = h.get_all_by_label_contains("More").collect();
    nodes.last().unwrap().click_accesskit();
    drop(nodes);
    h.run_steps(8);
    let before = h.state().doc.scene.clone();
    let prefab = std::fs::read_to_string("prefabs/tower.prefab.ron").unwrap();
    let (from, to) = (px(h, case.dot), px(h, case.to));
    drag(h, &[from, from + (to - from) * 0.4, to]);
    let file = (case.file)(entity(h, case.of));
    assert!((f64::from(file[0]) - case.want[0]).abs() < 0.02, "{file:?}");
    let rows: Vec<f64> = h
        .query_all_by_label("Prop sight")
        .filter_map(|n| n.accesskit_node().numeric_value())
        .collect();
    let told = rows.iter().any(|v| (v - f64::from(file[0])).abs() < 1e-6);
    assert!(told, "the Inspector shows {rows:?}, the file {file:?}");
    one_undo_step(h, &before);
    let now = std::fs::read_to_string("prefabs/tower.prefab.ron").unwrap();
    assert_eq!(now, prefab, "the prefab is another file's");
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);
}

/// A light's reach, and a spot's two cones, which stay in their order.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_lights_dots_change_what_the_inspector_shows() {
    let lamp = |name: &str, x: f32, kind| {
        let mut e = Entity::new(name).at([x, 0.5, 0.0]);
        e.light = Some(LightComponent {
            kind,
            radius: 1.5,
            ..Default::default()
        });
        e
    };
    let spot = LightKindDef::Spot {
        inner: 20.0,
        outer: 40.0,
    };
    let Some((mut h, _tmp, repo)) = editor(vec![
        lamp("point", -2.0, LightKindDef::Point),
        // (Along +Z, up from the ground.)
        lamp("spot", 1.0, spot),
    ]) else {
        return;
    };
    let reach = |e: &Entity| vec![e.light.as_ref().unwrap().radius];
    let cone = |e: &Entity| match e.light.as_ref().unwrap().kind {
        LightKindDef::Spot { inner, outer } => vec![outer, inner],
        LightKindDef::Point => panic!(),
    };
    // On the spot's rim, to its side.
    let rim = |deg: f32, x: f32, y: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        v(1.0 + x * s * 1.5, 0.5 + y * s * 1.5, c * 1.5)
    };
    let half = std::f32::consts::FRAC_1_SQRT_2;
    for case in [
        Case {
            of: "point",
            dot: v(-0.5, 0.5, 0.0),
            to: v(0.0, 0.5, 0.0),
            rows: &["Reach"],
            want: &[2.0],
            file: reach,
        },
        Case {
            of: "spot",
            dot: v(1.0, 0.5, 1.5),
            to: v(1.0, 0.5, 2.2),
            rows: &["Reach"],
            want: &[2.2],
            file: reach,
        },
        Case {
            of: "spot",
            dot: rim(40.0, 0.0, 1.0),
            to: rim(55.0, 0.0, 1.0),
            rows: &["Cone"],
            want: &[55.0, 20.0],
            file: cone,
        },
        // The outer cannot pass the inner: they go together.
        Case {
            of: "spot",
            dot: rim(40.0, 0.0, 1.0),
            to: rim(12.0, 0.0, 1.0),
            rows: &["Cone"],
            want: &[12.0, 12.0],
            file: cone,
        },
        Case {
            of: "spot",
            dot: rim(20.0, -half, half),
            to: rim(35.0, -half, half),
            rows: &["Cone"],
            want: &[40.0, 35.0],
            file: cone,
        },
    ] {
        // (Half a degree is a pixel and a half.)
        check_by(
            &mut h,
            &case,
            if case.rows == ["Cone"] { 0.7 } else { 0.02 },
        );
    }
    select(&mut h, &["spot"]);
    evidence(&mut h, "handles-spot.png");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Where the sun's dot is: from what the view looks at, toward it.
fn sun(h: &Harness<'static, App>) -> Pos2 {
    let (p, about) = (proj(h), h.state().scene_view.cam.target);
    let [x, y, z] = h.state().doc.scene.environment.light.dir;
    let to = turn::unit(v(-x, -y, -z));
    p.project(about + to * p.world_per_px(about, SUN_PX))
        .unwrap()
}

/// With nothing selected, where the Inspector shows the scene, the sun has a
/// dot; with something selected it has none.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_suns_dot_changes_the_scenes_light() {
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [2.0, 0.0, 0.0])]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let angles = |h: &Harness<'static, App>| {
        let (a, e) = sun_angles(h.state().doc.scene.environment.light.dir);
        let file = [f64::from(a), f64::from(e)];
        let rows = [shown(h, "Azimuth")[0], shown(h, "Elevation")[0]];
        assert!(close(&rows, &file, 0.01), "{rows:?} {file:?}");
        file
    };
    let was = angles(&h);
    for steps in [false, true] {
        let from = sun(&h);
        let to = from + Vec2::new(34.0, 17.0);
        h.state_mut().scene_view.tools.snap = steps;
        drag(&mut h, &[from, from + (to - from) * 0.4, to]);
        let now = angles(&h);
        assert!(!close(&now, &was, 1.0), "{now:?}");
        if steps {
            let whole = |v: &f64| ((v / 15.0).round() * 15.0 - v).abs() < 0.01;
            assert!(now.iter().all(whole), "{now:?}");
        } else {
            assert!((sun(&h) - to).length() < 1.5, "under the mouse");
        }
        assert!(h.state().doc.selection().is_empty(), "nothing was selected");
        one_undo_step(&mut h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    }
    evidence(&mut h, "handles-sun.png");
    // With an entity selected the same drag is a box select.
    let from = sun(&h);
    h.state_mut().scene_view.tools.snap = false;
    select(&mut h, &["a"]);
    drag(
        &mut h,
        &[from, from + Vec2::new(5.0, 9.0), from + Vec2::splat(12.0)],
    );
    assert!(h.state().doc.scene == before);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The steps of the magnet and of Ctrl, both sides with Shift, a vertex with
/// V and a surface with Ctrl + Shift: what issue #332 has for the entities.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_dots_take_steps_and_land_on_things() {
    let cube = ShapeDef::Box { size: [1.0; 3] };
    let Some((mut h, _tmp, repo)) = editor(vec![
        collides("box", -2.0, cube, [0.0, 0.5, 0.0]),
        crate_at("wall", [1.1, 0.0, 0.0]),
    ]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    let face = v(-1.5, 0.5, 0.0);
    // What is held, the magnet, V, where the mouse goes; how wide it is then
    // and how far its middle went, and how near to that.
    for (keys, magnet, vertex, to, wide, off) in [
        (Modifiers::NONE, false, false, v(-0.9, 0.5, 0.0), 1.6, 0.02),
        (Modifiers::NONE, true, false, v(-0.9, 0.5, 0.0), 1.5, 1e-5),
        (ctrl, false, false, v(-0.9, 0.5, 0.0), 1.5, 1e-5),
        (ctrl, true, false, v(-0.9, 0.5, 0.0), 1.6, 0.02),
        (Modifiers::SHIFT, false, false, v(-0.9, 0.5, 0.0), 2.2, 0.03),
        (Modifiers::NONE, true, true, v(0.6, 1.0, -0.5), 3.1, 1e-5),
        (
            ctrl | Modifiers::SHIFT,
            false,
            false,
            v(1.1, 1.0, 0.1),
            3.6,
            0.02,
        ),
    ] {
        let what = format!("{keys:?}, magnet {magnet}, V {vertex}");
        select(&mut h, &["box"]);
        h.state_mut().scene_view.tools.snap = magnet;
        if vertex {
            h.key_down(Key::V);
        }
        h.run_steps(1);
        let (from, to) = (px(&h, face), px(&h, to));
        h.input_mut().modifiers = keys;
        drag(&mut h, &[from, from + (to - from) * 0.4, to]);
        h.input_mut().modifiers = Modifiers::NONE;
        if vertex {
            h.key_up(Key::V);
        }
        h.run_steps(2);
        let c = collider(entity(&h, "box"));
        let ShapeDef::Box { size } = c.shape else {
            panic!()
        };
        // (The other face stays, but with Shift, where the middle does.)
        let middle = if keys == Modifiers::SHIFT {
            0.0
        } else {
            (wide - 1.0) / 2.0
        };
        assert!((size[0] - wide).abs() < off, "{what}: {size:?}");
        assert!((c.offset[0] - middle).abs() < off, "{what}: {:?}", c.offset);
        assert_eq!((size[1], size[2]), (1.0, 1.0));
        assert_eq!((c.offset[1], c.offset[2]), (0.5, 0.0));
        one_undo_step(&mut h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Press the dot of `ball` at its right and pull, the button still down at
/// the end: where the button went down.
fn hold(h: &mut Harness<'static, App>, keys: Modifiers) -> Pos2 {
    let from = px(h, v(0.6, 0.6, 0.0));
    h.hover_at(from);
    h.run_steps(2);
    h.input_mut().modifiers = keys;
    h.drag_at(from);
    h.run_steps(1);
    for k in [20.0, 50.0] {
        h.hover_at(from + Vec2::new(k, 0.0));
        h.run_steps(1);
    }
    assert!(tools(h).dragging());
    from
}

/// A dot's drag ends as an entity's does: Esc puts the number back, Ctrl+Z
/// undoes it, and it does not outlive its entity, its view or the window's
/// focus.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_dots_drag_ends_with_what_it_dragged() {
    let round = ShapeDef::Sphere { radius: 0.6 };
    let Some((mut h, _tmp, repo)) = editor(vec![
        collides("ball", 0.0, round, [0.0, 0.6, 0.0]),
        crate_at("other", [3.0, 0.0, 0.0]),
    ]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    let radius = |h: &Harness<'static, App>| match collider(entity(h, "ball")).shape {
        ShapeDef::Sphere { radius } => radius,
        _ => panic!(),
    };
    let go_on = |h: &mut Harness<'static, App>, from: Pos2| {
        for k in [70.0, 90.0] {
            h.hover_at(from + Vec2::new(k, 0.0));
            h.run_steps(1);
        }
        h.drop_at(from + Vec2::new(90.0, 0.0));
        h.input_mut().modifiers = Modifiers::NONE;
        h.run_steps(3);
        assert!(!tools(h).dragging());
    };

    // Esc: no undo step, and the selection stays.
    select(&mut h, &["ball"]);
    let from = hold(&mut h, Modifiers::NONE);
    assert!(radius(&h) > 0.7);
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(h.state().doc.scene == before, "all put back");
    go_on(&mut h, from);
    assert!(h.state().doc.scene == before && !h.state().doc.can_undo());
    assert_eq!(h.state().doc.selection(), [vec![0]]);

    // Ctrl+Z, and the redo.
    let from = hold(&mut h, Modifiers::NONE);
    h.key_press_modifiers(ctrl, Key::Z);
    h.run_steps(2);
    assert!(h.state().doc.scene == before);
    go_on(&mut h, from);
    assert!(h.state().doc.scene == before);
    assert!(h.state_mut().doc.redo() && radius(&h) > 0.7);
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);

    // Let go over the game, and back by a click on the tab.
    let from = hold(&mut h, Modifiers::NONE);
    let there = radius(&h);
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(3);
    h.drop_at(from + Vec2::new(50.0, 0.0));
    h.run_steps(2);
    let header = h.state().first_tab_header(Tab::Scene).unwrap();
    h.hover_at(header);
    h.run_steps(1);
    h.drag_at(header);
    h.run_steps(1);
    h.drop_at(header);
    h.run_steps(3);
    assert!(h.query_by_label("View orientation").is_some());
    go_on(&mut h, from);
    assert_eq!(radius(&h), there);
    one_undo_step(&mut h, &before);
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);

    // Another window, the button's end never told.
    let from = hold(&mut h, Modifiers::NONE);
    h.event(egui::Event::WindowFocused(false));
    h.run_steps(1);
    let there = radius(&h);
    h.event(egui::Event::WindowFocused(true));
    for k in [70.0, 90.0] {
        h.hover_at(from + Vec2::new(k, 0.0));
        h.run_steps(1);
    }
    assert!(!tools(&h).dragging());
    assert_eq!(radius(&h), there);
    one_undo_step(&mut h, &before);
    assert!(h.state_mut().doc.undo());
    h.run_steps(2);

    // Delete: "other" is where "ball" was in the list.
    let from = hold(&mut h, Modifiers::NONE);
    h.key_press(Key::Delete);
    h.run_steps(2);
    go_on(&mut h, from);
    assert!(h.state().doc.scene.entities[..] == before.entities[1..]);
    assert!(h.state_mut().doc.undo());
    assert!(h.state().doc.scene == before, "one step");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// T and the toolbar's button; the other tools have no dots and do no work
/// for them, this one has no arrows and one dot, the sun's, with nothing
/// selected. A click on a dot is not one on what is behind it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_shape_tool_by_key_and_button() {
    let round = ShapeDef::Sphere { radius: 0.6 };
    let mut behind = crate_at("behind", [1.0, 0.0, 2.0]);
    behind.transform.scale = [2.0; 3];
    let Some((mut h, _tmp, repo)) =
        editor(vec![collides("ball", 0.0, round, [0.0, 0.6, 0.0]), behind])
    else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let mode = |h: &Harness<'static, App>| h.state().scene_view.gizmo;
    let dotted = |h: &mut Harness<'static, App>| {
        let was = tools(h).work.dotted;
        for i in 0..5 {
            h.hover_at(Pos2::new(700.0 + i as f32 * 9.0, 400.0));
            h.run_steps(1);
        }
        tools(h).work.dotted - was
    };
    h.key_press(Key::W);
    h.run_steps(2);
    assert_eq!(mode(&h), GizmoMode::Translate);
    select(&mut h, &["ball"]);
    assert_eq!(dotted(&mut h), 0, "another tool");
    let dot = px(&h, v(0.6, 0.6, 0.0));
    let to = dot + Vec2::new(40.0, 0.0);
    drag(&mut h, &[dot, dot + Vec2::new(15.0, 0.0), to]);
    // (The Move tool may have a handle of its own there.)
    let of = |scene: &Scene| scene.entities[0].collider.clone();
    assert_eq!(of(&h.state().doc.scene), of(&before), "no dot to take");
    while h.state().doc.can_undo() {
        h.state_mut().doc.undo();
    }
    h.run_steps(2);
    assert!(h.state().doc.scene == before);

    click(&mut h, crate::theme::icon::POLYGON);
    assert_eq!(mode(&h), GizmoMode::Shape);
    select(&mut h, &["ball"]);
    assert!(dotted(&mut h) > 0);
    // The green arrow's place: nothing moves.
    let up = px(&h, Vec3::ZERO) - Vec2::new(0.0, 60.0);
    drag(
        &mut h,
        &[up, up - Vec2::new(0.0, 5.0), up - Vec2::new(0.0, 9.0)],
    );
    assert!(h.state().doc.scene == before, "no arrows");

    // A click: on the dot, then beside it, on the crate behind.
    let press = |h: &mut Harness<'static, App>, at: Pos2| {
        h.hover_at(at);
        h.run_steps(1);
        h.drag_at(at);
        h.run_steps(1);
        h.drop_at(at);
        h.run_steps(3);
    };
    select(&mut h, &["ball"]);
    press(&mut h, dot);
    assert_eq!(h.state().doc.selection(), [vec![0]], "still the ball");
    assert!(h.state().doc.scene == before);
    press(&mut h, dot + Vec2::new(30.0, -10.0));
    assert_eq!(h.state().doc.selection(), [vec![1]], "the crate behind");
    assert_eq!(dotted(&mut h), 0, "a model alone has no dots");

    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    let frames = h.ctx.cumulative_frame_nr();
    let sun = dotted(&mut h) as u64;
    assert!(sun <= h.ctx.cumulative_frame_nr() - frames, "one a frame");
    assert!(sun > 0);
    // The view hidden, or the hand's: none.
    h.key_press(Key::Q);
    h.run_steps(2);
    assert_eq!(dotted(&mut h), 0, "the View tool");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Of two blocks of one kind the second's dot changes the second, in the file
/// and in the Inspector.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_second_block_of_a_kind_has_dots() {
    let guard = |sight: f32, up: f32| PropsComponent {
        kind: "guard".into(),
        enabled: true,
        fields: vec![
            PropField::new("sight", PropValue::F32(sight)),
            PropField::new("eyes", PropValue::Vec3([0.0, up, 0.0])),
        ],
    };
    let mut e = Entity::new("two");
    e.set_blocks(vec![guard(1.0, 0.0), guard(0.75, 2.0)]);
    let Some((mut h, _tmp, repo)) = editor(vec![e.clone()]) else {
        return;
    };
    select(&mut h, &["two"]);
    let before = h.state().doc.scene.clone();
    let (from, to) = (px(&h, v(0.75, 2.0, 0.0)), px(&h, v(1.25, 2.0, 0.0)));
    drag(&mut h, &[from, from + (to - from) * 0.4, to]);
    let now = entity(&h, "two").clone();
    assert_eq!(now.blocks[0], e.blocks[0], "the first is another's");
    let PropValue::F32(sight) = now.blocks[1].fields[0].value else {
        panic!()
    };
    assert!((sight - 1.25).abs() < 0.02, "{sight}");
    assert_eq!(all_shown(&h, "sight"), [[1.0], [f64::from(sight)]]);
    evidence(&mut h, "handles-two-blocks.png");
    one_undo_step(&mut h, &before);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The view along an axis of [`axis_view`], parallel.
fn look_along(h: &mut Harness<'static, App>, side: usize) {
    let mut cam = OrbitCam::default();
    let (yaw, pitch) = axis_view(side, cam.yaw);
    cam.view_from(yaw, pitch);
    while cam.step(0.1) {}
    cam.ortho = true;
    h.state_mut().scene_view.cam = cam;
    h.run_steps(3);
}

/// Along an axis two dots are over the offset's, seen end on. The offset is
/// what the mouse takes there, and where there is none it takes nothing: not
/// a box to select with either.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_middle_of_a_shape_in_a_view_along_an_axis() {
    let round = ShapeDef::Sphere { radius: 0.6 };
    let mut area = Entity::new("area").at([3.0, 0.6, 0.0]);
    area.props = Some(PropsComponent {
        kind: "guard".into(),
        enabled: true,
        fields: vec![PropField::new("area", PropValue::Vec3([1.0; 3]))],
    });
    let Some((mut h, _tmp, repo)) =
        editor(vec![collides("ball", 0.0, round, [0.0, 0.6, 0.0]), area])
    else {
        return;
    };
    let before = h.state().doc.scene.clone();
    for side in 0..6 {
        look_along(&mut h, side);
        select(&mut h, &["ball"]);
        let from = px(&h, v(0.0, 0.6, 0.0)) + Vec2::new(2.0, 1.0);
        let way = Vec2::new(40.0, 25.0);
        drag(&mut h, &[from, from + way * 0.4, from + way]);
        let now = collider(entity(&h, "ball"));
        assert!(matches!(now.shape, ShapeDef::Sphere { radius } if radius == 0.6));
        let [x, y, z] = now.offset;
        let kept = [x == 0.0, y == 0.6, z == 0.0];
        assert_eq!(kept, [0, 1, 2].map(|k| k == side % 3), "from {side}");
        assert!((px(&h, v(x, y, z)) + Vec2::new(2.0, 1.0) - from - way).length() < 1.5);
        assert_eq!(h.state().doc.selection(), [vec![0]], "from {side}");
        if side == 5 {
            evidence(&mut h, "handles-front.png");
        }
        one_undo_step(&mut h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);

        select(&mut h, &["area"]);
        // (Off its middle: a box from there would not have it.)
        let from = px(&h, v(3.0, 0.6, 0.0)) + Vec2::new(2.0, 1.0);
        drag(&mut h, &[from, from + way * 0.4, from + way]);
        assert!(h.state().doc.scene == before, "from {side}");
        assert_eq!(h.state().doc.selection(), [vec![1]], "from {side}");
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// A tool's key in the middle of a drag is for what comes after it: the drag
/// goes on, and is over with the button. Then the wheel zooms, and no key
/// nor the mouse does anything to what it dragged.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drag_is_its_tools_until_the_button_is_up() {
    let round = ShapeDef::Sphere { radius: 0.6 };
    let Some((mut h, _tmp, repo)) = editor(vec![
        collides("ball", 0.0, round, [0.0, 0.6, 0.0]),
        crate_at("other", [3.0, 0.0, 0.0]),
    ]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    // The button is up over `at`.
    let is_over = |h: &mut Harness<'static, App>, at: Pos2, what: &str| {
        assert!(!tools(h).dragging(), "{what}");
        h.hover_at(at);
        h.run_steps(2);
        let there = h.state().doc.scene.clone();
        let dist = h.state().scene_view.cam.dist;
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, 120.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(8);
        let now = h.state().scene_view.cam.dist;
        assert!(now < dist - 0.1, "{what}: the wheel zooms, {dist} {now}");
        for key in [Key::T, Key::W, Key::T] {
            h.key_press(key);
            h.run_steps(2);
            for to in [at + Vec2::new(60.0, 35.0), at] {
                h.hover_at(to);
                h.run_steps(1);
            }
        }
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(h.state().doc.scene == there, "{what}");
        h.state_mut().scene_view.cam = OrbitCam::default();
        h.run_steps(2);
        one_undo_step(h, &before);
        assert!(h.state_mut().doc.undo());
        h.run_steps(2);
    };
    let radius = |h: &Harness<'static, App>| match collider(entity(h, "ball")).shape {
        ShapeDef::Sphere { radius } => radius,
        _ => panic!(),
    };
    for key in [Key::Q, Key::W, Key::E, Key::R] {
        let what = format!("a dot, then {key:?}");
        select(&mut h, &["ball"]);
        let from = hold(&mut h, Modifiers::NONE);
        let there = radius(&h);
        h.key_press(key);
        h.run_steps(2);
        let to = from + Vec2::new(80.0, 0.0);
        h.hover_at(to);
        h.run_steps(1);
        assert!(radius(&h) > there + 0.1, "{what}: it goes on");
        h.drop_at(to);
        h.run_steps(3);
        is_over(&mut h, to, &what);
    }
    let height = |h: &Harness<'static, App>| entity(h, "other").transform.pos[1];
    for key in [Key::Q, Key::T, Key::E] {
        let what = format!("an arrow, then {key:?}");
        h.key_press(Key::W);
        h.run_steps(2);
        select(&mut h, &["other"]);
        let (from, way) = hold_up(&mut h, Modifiers::NONE);
        let there = height(&h);
        h.key_press(key);
        h.run_steps(2);
        let to = from + way * 80.0;
        h.hover_at(to);
        h.run_steps(1);
        assert!(height(&h) > there + 0.1, "{what}: it goes on");
        h.drop_at(to);
        h.run_steps(3);
        is_over(&mut h, to, &what);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Delete and then Esc with the button down, another tool's key before them
/// or not: the entity that is now where the other was in the list gets none
/// of its numbers.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn esc_after_delete_writes_nothing() {
    let round = ShapeDef::Sphere { radius: 0.6 };
    let Some((mut h, _tmp, repo)) = editor(vec![
        collides("ball", 0.0, round, [0.0, 0.6, 0.0]),
        crate_at("other", [3.0, 0.0, 0.0]),
    ]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let event = |key: Key, pressed: bool| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let both = [event(Key::Delete, true), event(Key::Escape, true)];
    for key in [None, Some(Key::Q), Some(Key::W)] {
        for when in ["in the same frame", "in the next frame", "later"] {
            h.key_press(Key::T);
            h.run_steps(2);
            select(&mut h, &["ball"]);
            let from = hold(&mut h, Modifiers::NONE);
            if let Some(key) = key {
                h.key_press(key);
                h.run_steps(2);
            }
            // (The harness gives each event it is sent a frame of its own.)
            match when {
                "in the same frame" => h.input_mut().events.extend(both.clone()),
                "in the next frame" => both.iter().for_each(|e| h.event(e.clone())),
                _ => {
                    h.key_press(Key::Delete);
                    h.run_steps(3);
                    h.key_press(Key::Escape);
                }
            }
            h.run_steps(1);
            for key in [Key::Delete, Key::Escape] {
                h.event(event(key, false));
            }
            h.run_steps(2);
            h.drop_at(from + Vec2::new(50.0, 0.0));
            h.run_steps(3);
            let what = format!("{key:?}, Esc {when}");
            let now = &h.state().doc.scene.entities;
            assert!(now[..] == before.entities[1..], "{what}");
            assert!(!tools(&h).dragging(), "{what}");
            while h.state().doc.can_undo() {
                h.state_mut().doc.undo();
            }
            h.run_steps(2);
            assert!(h.state().doc.scene == before, "{what}");
        }
    }
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Alt + a drag turns the view, also from over a dot.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn alt_turns_the_view_from_over_a_dot() {
    let round = ShapeDef::Sphere { radius: 0.6 };
    let Some((mut h, _tmp, repo)) = editor(vec![collides("ball", 0.0, round, [0.0, 0.6, 0.0])])
    else {
        return;
    };
    select(&mut h, &["ball"]);
    let before = h.state().doc.scene.clone();
    let yaw = h.state().scene_view.cam.yaw;
    let from = px(&h, v(0.6, 0.6, 0.0));
    h.input_mut().modifiers = Modifiers::ALT;
    let way = Vec2::new(60.0, 0.0);
    drag(&mut h, &[from, from + way * 0.4, from + way]);
    h.input_mut().modifiers = Modifiers::NONE;
    h.run_steps(2);
    let now = h.state().scene_view.cam.yaw;
    assert!((now - yaw).abs() > 0.05, "{yaw} {now}");
    assert!(h.state().doc.scene == before && !h.state().doc.can_undo());
    assert_eq!(h.state().doc.selection(), [vec![0]]);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// A prefab has no sun of its own: with nothing selected in it there is no
/// dot, and no work for one.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_has_no_suns_dot() {
    let Some((mut h, _tmp, repo)) = editor(vec![crate_at("a", [2.0, 0.0, 0.0])]) else {
        return;
    };
    for (prefab, cmd) in [
        (true, Cmd::EditPrefab("prefabs/tower".into())),
        (false, Cmd::ExitPrefab),
    ] {
        h.state_mut().cmds.push(cmd);
        h.run_steps(6);
        h.state_mut().cmds.push(Cmd::Select(None));
        h.run_steps(4);
        assert_eq!(h.state().doc.is_prefab(), prefab);
        assert_eq!(h.state().view_input().prefab, prefab);
        assert_eq!(h.state().scene_view.gizmo, GizmoMode::Shape);
        let before = h.state().doc.scene.clone();
        let was = tools(&h).work.dotted;
        let from = sun(&h);
        let way = Vec2::new(34.0, 17.0);
        drag(&mut h, &[from, from + way * 0.4, from + way]);
        assert_eq!(tools(&h).work.dotted == was, prefab);
        assert_eq!(h.state().doc.scene == before, prefab);
    }
    no_errors(&h);
    leave_temp_project(&repo);
}
