//! Headless flows of the Inspector on several entities, its searchable
//! references, its lists, its defaults and the values it copies (issue #330).
//! Run as [`crate::ui_tests`] says. What needs no window is in
//! `multi/tests.rs`.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use trino_scene::{
    BlockRef, CameraComponent, Entity, ParticlesComponent, PropValue, Scene, ShapeDef,
};

use crate::app::{App, AssetSel, Cmd, Tab};
use crate::large_scene::{busy, level};
use crate::panels::assets::AssetTab;
use crate::panels::pickers;
use crate::ui_tests::{
    assets_label, evidence, find, leave_temp_project, set_value, temp_project_app_with, wait_for,
};
use crate::ui_tests_props::each_step_is_one_undo;

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "guard", fields: [
        (key: "speed", default: F32(1.5), min: 0.0, max: 9.0),
        (key: "door", default: Entity("")),
        (key: "opens", default: Block((entity: "")), block: "lock"),
        (key: "look", default: Asset("models/crate")),
        (key: "loud", default: Bool(false)),
        (key: "says", default: Text("hi")),
        (key: "waits", default: I32s([1, 2])),
        (key: "stops", default: Structs([]), fields: [(key: "wait", default: F32(1.0))]),
    ]),
    (kind: "lock", fields: [(key: "n", default: I32(0))]),
])"#;

/// A guard and its values.
fn guard(name: &str, x: f32, speed: f32, waits: &str) -> String {
    format!(
        r#"(name: "{name}", transform: (pos: ({x:?}, 0.0, 0.0),
                rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            collider: Some((shape: Box(size: (1.0, 1.0, {speed:?})))),
            light: Some((radius: {speed:?}, intensity: 1.0)),
            props: Some((kind: "guard", fields: [
                (key: "speed", value: F32({speed:?})), (key: "door", value: Entity("")),
                (key: "opens", value: Block((entity: ""))),
                (key: "look", value: Asset("models/crate")), (key: "loud", value: Bool(false)),
                (key: "says", value: Text("{name}")), (key: "waits", value: I32s({waits})),
                (key: "stops", value: Structs([
                    [(key: "wait", value: F32(1.0))], [(key: "wait", value: F32(2.0))],
                    [(key: "wait", value: F32(3.0))]])),
            ])))"#
    )
}

fn scene() -> String {
    let others: String = (0..17)
        .map(|i| guard(&format!("g{i}"), 10.0 + i as f32, 4.0, "[8, 9]") + ",\n")
        .collect();
    format!(
        r#"(version: 14, name: "s", entities: [
    {},
    {},
    (name: "gate", blocks: [
        (kind: "lock", fields: [(key: "n", value: I32(1))]),
        (kind: "lock", fields: [(key: "n", value: I32(2))])]),
    (name: "bare"),
    (name: "yard", children: [(name: "post", collider: Some((shape: Sphere(radius: 1.0))))]),
    (name: "box", model: Some((path: "models/crate")), sound: Some((path: "sounds/beep"))),
    {others}
])"#,
        guard("one", 1.0, 2.0, "[1, 2, 3]"),
        guard("two", 5.0, 3.0, "[4, 5, 6]"),
    )
}

type App_ = Harness<'static, App>;

fn project(size: egui::Vec2) -> Option<(App_, tempfile::TempDir, std::path::PathBuf)> {
    Scene::from_ron(&scene()).unwrap();
    let app = temp_project_app_with(size, |_, to| {
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        std::fs::write(to.join("scenes/showcase.scene.ron"), scene()).unwrap();
    })?;
    let log = &app.0.state().log.entries;
    let wrong = log.iter().find(|l| l.level == crate::log::Level::Error);
    assert!(wrong.is_none(), "{}", wrong.unwrap().text);
    Some(app)
}

/// Select these, the first the active one.
fn select(h: &mut App_, names: &[&str]) {
    let s = &h.state().doc.scene;
    let paths = names.iter().map(|n| find(s, n)).collect();
    h.state_mut().cmds.push(Cmd::SelectMany(paths));
    h.run_steps(4);
}

fn entity(h: &App_, name: &str) -> Entity {
    let s = &h.state().doc.scene;
    s.get(&find(s, name)).unwrap().clone()
}

fn value(h: &App_, name: &str, key: &str) -> PropValue {
    let e = entity(h, name);
    e.block("guard", 0).unwrap().get(key).unwrap().clone()
}

fn press(h: &mut App_, label: &str) {
    match h.query_by_label(label) {
        Some(n) => n.click_accesskit(),
        // (An icon goes before a button's words.)
        None => h.get_by_label_contains(label).click_accesskit(),
    }
    h.run_steps(4);
}

/// Open the marked label called `row` and choose `what`.
fn ask(h: &mut App_, row: &str, what: &str) {
    press(h, row);
    press(h, what);
    let open = egui::Popup::is_any_open(&h.ctx);
    assert!(!open, "the menu of {row} stays after {what}");
}

/// The text a widget shows.
fn shows(h: &App_, label: &str) -> String {
    let n = h.get_by_label(label);
    n.accesskit_node().value().unwrap_or_default()
}

/// Hold the button at `from` and let go at `to`.
fn drag(h: &mut App_, from: egui::Pos2, to: egui::Pos2) {
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=8 {
        h.hover_at(from + (to - from) * (i as f32 / 8.0));
        h.run_steps(1);
    }
    h.run_steps(1);
    h.drop_at(to);
    h.run_steps(4);
}

/// Type `text` in the field called `label`, and Enter.
fn write_in(h: &mut App_, label: &str, text: &str) {
    h.get_by_label(label).focus();
    h.run_steps(2);
    h.get_by_label(label).type_text(text);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

/// Where a widget is, once it is in view and the panel stopped moving.
fn place(h: &mut App_, label: &str) -> egui::Rect {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(12);
    for _ in 0..40 {
        let was = h.get_by_label(label).rect();
        h.run_steps(3);
        if h.get_by_label(label).rect() == was {
            return was;
        }
    }
    panic!("{label} does not stop moving");
}

/// The row of `name` in the Hierarchy, on the left of what has that text.
fn row(h: &App_, name: &str) -> egui::Rect {
    let all = h.query_all_by_label(name).map(|n| n.rect());
    all.min_by(|a, b| a.min.x.total_cmp(&b.min.x)).unwrap()
}

/// What twenty entities share is edited at once: a number typed, dragged, a
/// box ticked, a text, a component put on and taken off, a block added and
/// taken out. Each is one undo step, and what was not touched stays as each
/// had it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_selection_is_edited_as_one() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let mut names = vec!["one".to_string(), "two".into()];
    names.extend((0..17).map(|i| format!("g{i}")));
    names.push("bare".into());
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    select(&mut h, &names);
    h.get_by_label_contains("20 selected: an edit is of all");
    // What differs says so and shows none of the values.
    for (mark, number) in [
        ("Mixed transform.pos", "Position X"),
        ("Mixed light.radius", "Light reach"),
        ("Mixed Prop speed", "Prop speed"),
    ] {
        assert!(h.query_by_label_contains(mark).is_some(), "{mark}");
        assert_eq!(shows(&h, number), "\u{2014}", "{number}");
    }
    assert_ne!(shows(&h, "Position Y"), "\u{2014}", "they share that one");
    assert!(h.query_by_label_contains("Mixed light.intensity").is_none());
    // The one without a light says who has it.
    assert_eq!(
        h.query_all_by_label_contains("19 of the 20 selected have it")
            .count(),
        3,
        "the collider, the light and the block"
    );

    let xs = |h: &App_| [("one"), "two", "g3", "bare"].map(|n| entity(h, n).transform.pos[0]);
    assert_eq!(xs(&h), [1.0, 5.0, 13.0, 0.0]);
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a number dragged goes along", &mut |h| {
                let from = place(h, "Position X").center();
                drag(h, from, from + egui::vec2(40.0, 0.0));
                let [a, b, c, d] = xs(h);
                let by = a - 1.0;
                assert!(by > 0.5, "{by}");
                for (was, now) in [(5.0, b), (13.0, c), (0.0, d)] {
                    assert!((now - was - by).abs() < 1e-4, "{was} to {now}, by {by}");
                }
                assert_eq!(h.state().doc.sel.others().len(), 19, "all still selected");
            }),
            ("a number typed is the same", &mut |h| {
                write_in(h, "Position X", "7");
                assert_eq!(xs(h), [7.0; 4]);
                assert_eq!(shows(h, "Position X"), "7.00");
            }),
            ("the number the one shown has", &mut |h| {
                write_in(h, "Light reach", "2");
                for n in ["one", "two", "g16"] {
                    assert_eq!(entity(h, n).light.unwrap().radius, 2.0, "{n}");
                }
            }),
            ("a number of a component", &mut |h| {
                set_value(h, "Light reach", 6.0);
                for n in ["one", "two", "g16"] {
                    assert_eq!(entity(h, n).light.unwrap().radius, 6.0, "{n}");
                }
                assert!(entity(h, "bare").light.is_none());
            }),
            ("a component to who lacks it", &mut |h| {
                press(h, "Give light to all");
                assert_eq!(entity(h, "bare").light.unwrap().radius, 6.0);
            }),
            ("a shape", &mut |h| {
                // (A choice of the one shown is a choice too.)
                ask(h, "Mixed collider.shape.size", "Give all the value shown");
                let size = ShapeDef::Box {
                    size: [1.0, 1.0, 2.0],
                };
                assert_eq!(entity(h, "g5").collider.unwrap().shape, size);
            }),
            ("a number of a block", &mut |h| {
                set_value(h, "Prop speed", 5.0);
                assert_eq!(value(h, "two", "speed"), PropValue::F32(5.0));
                assert_eq!(value(h, "g9", "speed"), PropValue::F32(5.0));
                assert_eq!(value(h, "g9", "waits"), PropValue::I32s(vec![8, 9]));
            }),
            ("a text", &mut |h| {
                assert_eq!(value(h, "two", "says"), PropValue::Text("two".into()));
                write_in(h, "Prop says", "ho");
                for n in ["one", "two", "g0"] {
                    assert_eq!(value(h, n, "says"), PropValue::Text("ho".into()), "{n}");
                }
            }),
            ("a component off", &mut |h| {
                h.get_by_label_contains("Add component").scroll_to_me();
                h.run_steps(4);
                press(h, "Remove light");
                for n in ["one", "g2", "bare"] {
                    assert!(entity(h, n).light.is_none(), "{n}");
                }
            }),
            ("and on", &mut |h| {
                press(h, "Add component");
                press(h, "  Light");
                egui::Popup::close_all(&h.ctx);
                h.run_steps(3);
                for n in ["one", "g2", "bare"] {
                    assert!(entity(h, n).light.is_some(), "{n}");
                }
            }),
            ("a block out", &mut |h| {
                press(h, "Remove guard");
                for n in ["one", "g2"] {
                    assert_eq!(entity(h, n).blocks().count(), 0, "{n}");
                }
            }),
        ],
    );
    assert_eq!(xs(&h), [7.0; 4]);
    leave_temp_project(&repo);
}

/// A box ticked for some shows as neither, and a click ticks it for all; what
/// only the others have is said.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_mixed_box_is_ticked_for_all() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    select(&mut h, &["one"]);
    press(&mut h, "Prop loud");
    assert_eq!(value(&h, "one", "loud"), PropValue::Bool(true));
    select(&mut h, &["one", "two", "g0"]);
    assert!(h.query_by_label_contains("Mixed Prop loud").is_some());
    // (The one shown has it ticked: a click is not "off".)
    press(&mut h, "Prop loud");
    for n in ["one", "two", "g0"] {
        assert_eq!(value(&h, n, "loud"), PropValue::Bool(true), "{n}");
    }
    assert!(h.query_by_label_contains("Mixed Prop loud").is_none());
    press(&mut h, "Prop loud");
    assert_eq!(value(&h, "g0", "loud"), PropValue::Bool(false), "now it is");
    assert_eq!(value(&h, "two", "speed"), PropValue::F32(3.0));

    select(&mut h, &["bare", "gate", "one", "box"]);
    let only = h.get_by_label_contains("Not on this one");
    let text = only.accesskit_node();
    let text = text.label().or_else(|| text.value()).unwrap();
    for part in [
        "model (1)",
        "light (1)",
        "props lock (1)",
        "props lock #2 (1)",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    leave_temp_project(&repo);
}

/// The effect and the camera of an entity (issue #339) are edited in all that
/// have one, and go back to their defaults.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_effect_and_a_camera_are_edited_as_one() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let smoke = ParticlesComponent::new("particles/campfire-smoke");
    let camera = |fov: f32, far: Option<f32>| CameraComponent {
        fov,
        far,
        ..CameraComponent::default()
    };
    for (name, fov) in [("one", 40.0), ("two", 70.0)] {
        select(&mut h, &[name]);
        let doc = &mut h.state_mut().doc;
        let path = doc.sel.active().cloned().unwrap();
        let e = doc.scene.get_mut(&path).unwrap();
        (e.particles, e.camera) = (Some(smoke.clone()), Some(camera(fov, None)));
        h.run_steps(3);
    }
    select(&mut h, &["one", "two", "box"]);
    assert!(h.query_by_label_contains("Not on this one").is_none());
    assert!(h.query_by_label_contains("Mixed camera.fov").is_some());
    let has = |h: &App_, want: Option<CameraComponent>, plays: bool| {
        for n in ["one", "two"] {
            let e = entity(h, n);
            let playing = e.particles.map(|p| p.playing);
            assert_eq!((e.camera, playing), (want, Some(plays)), "{n}");
        }
        let e = entity(h, "box");
        assert!(e.camera.is_none() && e.particles.is_none(), "it has none");
    };
    set_value(&mut h, "Camera field of view", 55.0);
    press(&mut h, "Camera has a far");
    press(&mut h, "Starts playing");
    has(&h, Some(camera(55.0, Some(100.0))), false);
    ask(&mut h, "Changed camera.far", "Reset to default");
    ask(&mut h, "Changed camera.fov", "Reset to default");
    ask(&mut h, "Changed particles.playing", "Reset to default");
    has(&h, Some(CameraComponent::default()), true);
    leave_temp_project(&repo);
}

/// A reference is found by typing, taken from the Hierarchy, and leads to
/// what it names; one that does not fit is refused.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_reference_is_searched_dropped_and_followed() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    select(&mut h, &["one", "two"]);
    let door = |h: &App_, n: &str| match value(h, n, "door") {
        PropValue::Entity(e) => e,
        other => panic!("{other:?}"),
    };
    let opens = |h: &App_, n: &str| match value(h, n, "opens") {
        PropValue::Block(b) => b,
        other => panic!("{other:?}"),
    };
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("typed", &mut |h| {
                press(h, "Prop door");
                evidence(h, "reference-open.png");
                h.get_by_label("Search options").type_text("POST yard");
                h.run_steps(3);
                evidence(h, "reference-typed.png");
                h.key_press(egui::Key::Enter);
                h.run_steps(4);
                assert_eq!(
                    (door(h, "one"), door(h, "two")),
                    ("yard/post".into(), "yard/post".into())
                );
                assert!(h.query_by_label("Search options").is_none(), "closed");
            }),
            ("dropped from the Hierarchy", &mut |h| {
                let to = place(h, "Prop door").center();
                drag(h, row(h, "gate").center(), to);
                assert_eq!(
                    (door(h, "one"), door(h, "two")),
                    ("gate".into(), "gate".into())
                );
                assert_eq!(h.state().doc.selection().len(), 2, "still these two");
            }),
            ("a block: the first of its kind", &mut |h| {
                let to = place(h, "Prop opens").center();
                drag(h, row(h, "gate").center(), to);
                let gate = BlockRef {
                    entity: "gate".into(),
                    nth: 0,
                };
                assert_eq!((opens(h, "one"), opens(h, "two")), (gate.clone(), gate));
            }),
        ],
    );
    // Without a block of the kind, it is no target.
    let before = h.state().doc.scene.clone();
    let to = place(&mut h, "Prop opens").center();
    let from = row(&h, "bare").center();
    drag(&mut h, from, to);
    assert_eq!(h.state().doc.scene, before);
    press(&mut h, "Select target of Prop door");
    let gate = find(&h.state().doc.scene, "gate");
    assert_eq!(h.state().doc.selection(), [gate]);
    leave_temp_project(&repo);
}

/// The same with assets: from the Assets panel, onto a component's field and
/// onto a field of props, and what is not of its kind is refused.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_asset_is_dropped_on_its_field_and_shown() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let tile = |h: &mut App_, tab: AssetTab, name: &str| {
        let app = h.state_mut();
        app.cmds.push(Cmd::FocusTab(Tab::Assets));
        app.assets_tab = tab;
        app.assets_filter = name.into();
        h.run_steps(6);
        assets_label(h, name).center() + egui::vec2(0.0, -40.0)
    };
    let mesh = |h: &App_| entity(h, "box").model.unwrap().path;
    select(&mut h, &["box"]);
    let model = "strider";
    wait_for(&mut h, "the models", |a| {
        a.project.models.contains_key("models/strider")
    });
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a mesh", &mut |h| {
                let from = tile(h, AssetTab::Models, model);
                let to = place(h, "Model mesh").center();
                drag(h, from, to);
                assert_eq!(mesh(h), format!("models/{model}"));
            }),
            ("a sound", &mut |h| {
                let from = tile(h, AssetTab::Audio, "jump");
                let role = egui::accesskit::Role::ComboBox;
                h.get_by_role_and_label(role, "Sound").scroll_to_me();
                h.run_steps(24);
                let to = h.get_by_role_and_label(role, "Sound").rect().center();
                drag(h, from, to);
                assert_eq!(entity(h, "box").sound.unwrap().path, "sounds/jump");
            }),
        ],
    );
    // A material is no mesh.
    let before = h.state().doc.scene.clone();
    let material = h.state().lib.materials.keys().next().unwrap().clone();
    let material = material.trim_start_matches("materials/").to_string();
    let from = tile(&mut h, AssetTab::Materials, &material);
    let to = place(&mut h, "Model mesh").center();
    drag(&mut h, from, to);
    assert_eq!(h.state().doc.scene, before);

    select(&mut h, &["one", "two"]);
    let from = tile(&mut h, AssetTab::Models, model);
    let to = place(&mut h, "Prop look").center();
    drag(&mut h, from, to);
    let path = format!("models/{model}");
    for n in ["one", "two"] {
        assert_eq!(value(&h, n, "look"), PropValue::Asset(path.clone()), "{n}");
    }
    press(&mut h, "Show asset of Prop look");
    let shown = matches!(&h.state().asset_sel, Some(AssetSel::Model(m)) if *m == path);
    assert!(shown);
    leave_temp_project(&repo);
}

/// What an instance changes in a part of its prefab goes to the instances of
/// that prefab, as an override of each; an instance of another prefab has no
/// such part and stays as it is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_is_overridden_in_every_instance() {
    use trino_scene::{Override, PropField};
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, |_, to| {
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        for name in ["lamp", "sign"] {
            let prefab = format!(
                r#"(version: 11, root: (name: "{name}", children: [(name: "bulb",
                    blocks: [(kind: "lock", fields: [(key: "n", value: I32(4))])])]))"#
            );
            std::fs::write(to.join(format!("prefabs/{name}.prefab.ron")), prefab).unwrap();
        }
        let of = |name: &str, prefab: &str| {
            format!(r#"(name: "{name}", prefab: Some((path: "prefabs/{prefab}"))),"#)
        };
        let all = [of("a", "lamp"), of("b", "lamp"), of("c", "sign")].concat();
        let scene = format!(r#"(version: 14, name: "s", entities: [{all}])"#);
        std::fs::write(to.join("scenes/showcase.scene.ron"), scene).unwrap();
    }) else {
        return;
    };
    let changes = |h: &App_| ["a", "b", "c"].map(|n| entity(h, n).prefab.unwrap().overrides);
    select(&mut h, &["a", "b", "c"]);
    assert!(h.query_by_label_contains("Mixed prefab.path").is_some());
    let more: Vec<_> = h.get_all_by_label_contains("More").collect();
    more.last().unwrap().click_accesskit();
    drop(more);
    h.run_steps(8);
    let own = |n: i32| Override {
        target: "bulb".into(),
        props: vec![PropField::new("n", PropValue::I32(n))],
        ..Override::default()
    };
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("its own value", &mut |h| {
                press(h, "Own n");
                assert_eq!(changes(h), [vec![own(4)], vec![own(4)], vec![]]);
            }),
            ("changed", &mut |h| {
                set_value(h, "Prop n", 9.0);
                assert_eq!(changes(h), [vec![own(9)], vec![own(9)], vec![]]);
            }),
            ("and given back", &mut |h| {
                press(h, "Own n");
                assert_eq!(changes(h), [vec![], vec![], vec![]]);
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// An element of a list is dragged to another place, and copied after
/// itself: numbers and structures.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_list_is_put_in_order_by_dragging() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1400.0)) else {
        return;
    };
    select(&mut h, &["one"]);
    let waits = |h: &App_| match value(h, "one", "waits") {
        PropValue::I32s(l) => l,
        other => panic!("{other:?}"),
    };
    let stops = |h: &App_| match value(h, "one", "stops") {
        PropValue::Structs(l) => l
            .iter()
            .map(|s| match s[0].value {
                PropValue::F32(w) => w,
                _ => panic!(),
            })
            .collect::<Vec<f32>>(),
        other => panic!("{other:?}"),
    };
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("the first to the end", &mut |h| {
                let last = place(h, "Element 2 of waits");
                let from = h.get_by_label("Element 0 of waits").rect().center();
                drag(h, from, last.center_bottom());
                assert_eq!(waits(h), [2, 3, 1]);
            }),
            ("the last before the second", &mut |h| {
                let to = place(h, "Element 1 of waits");
                let from = h.get_by_label("Element 2 of waits").rect().center();
                drag(h, from, to.center_top() + egui::vec2(0.0, 2.0));
                assert_eq!(waits(h), [2, 1, 3]);
            }),
            ("a copy", &mut |h| {
                ask(h, "Element 1 of waits", "Duplicate");
                assert_eq!(waits(h), [2, 1, 1, 3]);
            }),
            ("a structure up", &mut |h| {
                let to = place(h, "Element 0 of stops");
                let from = h.get_by_label("Element 2 of stops").rect().center();
                drag(h, from, to.center_top() + egui::vec2(0.0, 2.0));
                assert_eq!(stops(h), [3.0, 1.0, 2.0]);
            }),
            ("a copy of a structure", &mut |h| {
                press(h, "Duplicate Prop stops 0");
                assert_eq!(stops(h), [3.0, 3.0, 1.0, 2.0]);
            }),
        ],
    );
    // Let go of far above, or where it was: nothing.
    let before = h.state().doc.scene.clone();
    let from = place(&mut h, "Element 2 of waits").center();
    for to in [egui::pos2(from.x, 60.0), from + egui::vec2(9.0, 0.0)] {
        drag(&mut h, from, to);
        assert_eq!(h.state().doc.scene, before, "{to:?}");
    }
    // (The same element is taken when it is let go of in the list.)
    let to = place(&mut h, "Element 0 of waits").center_top() + egui::vec2(0.0, 2.0);
    let from = h.get_by_label("Element 2 of waits").rect().center();
    drag(&mut h, from, to);
    assert_eq!(waits(&h), [1, 2, 1, 3]);
    leave_temp_project(&repo);
}

/// What is not the default is marked, and goes back to it: a field, a block,
/// a component; one that is has no mark.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_field_and_a_block_go_back_to_their_defaults() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    select(&mut h, &["one", "two"]);
    set_value(&mut h, "Prop speed", 5.0);
    set_value(&mut h, "Light reach", 5.0);
    h.state_mut().doc.commit(true);
    for mark in ["Changed Prop speed", "Changed light.radius"] {
        assert!(h.query_by_label_contains(mark).is_some(), "{mark}");
    }
    // (With the words the row shows, for who hears them.)
    assert!(h.query_by_label("Reach: Changed light.radius").is_some());
    for same in ["Changed Prop loud", "Changed light.intensity"] {
        assert!(h.query_by_label_contains(same).is_none(), "{same}");
    }
    let reach = trino_scene::LightComponent::default().radius;
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a field of props", &mut |h| {
                ask(h, "Changed Prop speed", "Reset to default");
                for n in ["one", "two"] {
                    assert_eq!(value(h, n, "speed"), PropValue::F32(1.5), "{n}");
                }
                assert!(h.query_by_label_contains("Changed Prop speed").is_none());
            }),
            ("a field of a component", &mut |h| {
                ask(h, "Changed light.radius", "Reset to default");
                assert_eq!(entity(h, "two").light.unwrap().radius, reach);
            }),
            ("a block", &mut |h| {
                press(h, "Reset guard to its defaults");
                for n in ["one", "two"] {
                    assert_eq!(value(h, n, "waits"), PropValue::I32s(vec![1, 2]), "{n}");
                    assert_eq!(value(h, n, "says"), PropValue::Text("hi".into()), "{n}");
                }
                assert!(h.query_by_label("Reset guard to its defaults").is_none());
            }),
            ("a component", &mut |h| {
                press(h, "Reset collider to its defaults");
                let new = trino_scene::ColliderComponent::default();
                assert_eq!(entity(h, "two").collider, Some(new));
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// The next text the editor puts on the clipboard.
fn copied(h: &mut App_) -> String {
    for _ in 0..6 {
        h.step();
        for c in &h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                return t.clone();
            }
        }
    }
    panic!("nothing was copied");
}

/// A block's values, a light's too, go from one entity to others through the
/// clipboard, in one step; onto another kind they are refused, with the
/// reason, and an entity copied is still an entity.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn values_go_from_one_entity_to_others() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let said = |h: &App_, text: &str| h.state().log.entries.iter().any(|l| l.text.contains(text));
    let copy = |h: &mut App_, from: &str, button: &str| {
        select(h, &[from]);
        h.get_by_label(button).click_accesskit();
        copied(h)
    };
    let paste = |h: &mut App_, button: &str, text: &str| {
        h.get_by_label(button).click_accesskit();
        h.run_steps(2);
        h.event(egui::Event::Paste(text.into()));
        h.run_steps(4);
    };
    let block = copy(&mut h, "one", "Copy the values of guard");
    let light = copy(&mut h, "one", "Copy the values of light");
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a block", &mut |h| {
                select(h, &["two", "g0", "bare"]);
                paste(h, "Paste values on guard", &block);
                for n in ["two", "g0"] {
                    assert_eq!(value(h, n, "waits"), PropValue::I32s(vec![1, 2, 3]), "{n}");
                    assert_eq!(value(h, n, "says"), PropValue::Text("one".into()), "{n}");
                }
                assert_eq!(entity(h, "bare").blocks().count(), 0);
            }),
            ("a light", &mut |h| {
                select(h, &["two"]);
                paste(h, "Paste values on light", &light);
                assert_eq!(entity(h, "two").light, entity(h, "one").light);
            }),
        ],
    );
    let before = h.state().doc.scene.clone();
    select(&mut h, &["gate"]);
    paste(&mut h, "Paste values on lock", &block);
    assert!(said(
        &h,
        "has the values of props `guard`, and this is props `lock`"
    ));
    assert_eq!(h.state().doc.scene, before);
    // Asked for with others selected, it does not land on these.
    select(&mut h, &["two"]);
    h.get_by_label("Paste values on guard").click_accesskit();
    h.run_steps(2);
    let g0 = find(&h.state().doc.scene, "g0");
    h.state_mut().doc.select_only(Some(g0));
    h.event(egui::Event::Paste(block.clone()));
    h.run_steps(4);
    assert!(said(&h, "the selection is another one now"));
    assert_eq!(h.state().doc.scene, before);
    // The clipboard has no text: it says so, and waits no more.
    press(&mut h, "Paste values on guard");
    h.run_steps(4);
    assert!(said(&h, "nothing to paste"));
    // With no button pressed, a paste is an entity for the scene.
    h.event(egui::Event::Paste("(name: \"pasted\")".into()));
    h.run_steps(4);
    find(&h.state().doc.scene, "pasted");
    leave_temp_project(&repo);
}

/// Every command that leaves something else selected leaves nobody beside it:
/// what is typed next is its own.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_command_selects_what_it_made_alone() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let three = ["one", "two", "g0"];
    let xs = |h: &App_| three.map(|n| entity(h, n).transform.pos[0]);
    let before = xs(&h);
    let path = |h: &App_, name: &str| find(&h.state().doc.scene, name);
    type Make<'a> = &'a dyn Fn(&App_) -> Cmd;
    let commands: [(&str, Make); 4] = [
        ("create", &|_| Cmd::Create {
            parent: None,
            entity: Box::new(Entity::new("new")),
        }),
        ("duplicate", &|h| Cmd::Duplicate(path(h, "one"))),
        ("reparent", &|h| Cmd::Reparent {
            from: path(h, "box"),
            to: Some(path(h, "yard")),
        }),
        ("delete", &|h| Cmd::Delete(path(h, "box"))),
    ];
    for (what, cmd) in commands {
        select(&mut h, &three);
        assert_eq!(h.state().doc.selection().len(), 3);
        let cmd = cmd(&h);
        h.state_mut().cmds.push(cmd);
        h.run_steps(4);
        let selected = h.state().doc.selection();
        assert_eq!(selected.len(), usize::from(what != "delete"), "{what}");
        assert!(h.state().doc.sel.others().is_empty(), "{what}");
        if what != "delete" {
            write_in(&mut h, "Position X", "99");
            let made = h.state().doc.scene.get(&selected[0]).unwrap();
            assert_eq!(made.transform.pos[0], 99.0, "{what}");
        }
        assert_eq!(xs(&h), before, "{what}: these were not selected");
    }
    leave_temp_project(&repo);
}

/// The arrow keys move a number from where each has it, as a drag does, a
/// position and any other; typed and then dragged, they start from what was
/// typed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_step_of_the_arrow_keys_moves_each_from_its_place() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let three = ["one", "two", "g0"];
    select(&mut h, &three);
    let xs = |h: &App_| three.map(|n| entity(h, n).transform.pos[0]);
    let near = |a: [f32; 3], b: [f32; 3]| {
        let far = a.iter().zip(b).any(|(a, b)| (a - b).abs() > 1e-4);
        assert!(!far, "{a:?}, not {b:?}");
    };
    let before = xs(&h);
    h.get_by_label("Position X").focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    let up = xs(&h);
    let by = up[0] - before[0];
    assert!(by > 0.0, "{by}");
    near(up, before.map(|x| x + by));
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    near(xs(&h), before);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    // The bar of a screen reader is the same.
    let (target_node, target_tree) = h.get_by_label("Position X").accesskit_node().locate();
    h.event(egui::Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Increment,
            target_node,
            target_tree,
            data: None,
        },
    ));
    h.run_steps(3);
    let moved = xs(&h);
    near(moved, before.map(|x| x + moved[0] - before[0]));

    write_in(&mut h, "Position X", "5");
    assert_eq!(xs(&h), [5.0; 3]);
    let from = place(&mut h, "Position X").center();
    drag(&mut h, from, from + egui::vec2(34.0, 0.0));
    let [x, ..] = xs(&h);
    assert!(x > 5.5, "{x}");
    assert_eq!(xs(&h), [x; 3], "from what was typed");
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert_eq!(xs(&h), [5.0; 3], "the drag is a step of its own");
    leave_temp_project(&repo);
}

/// What the buttons of the Inspector do is done to each with its own values,
/// and what is chosen is everybody's though the one shown has it already.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_button_does_it_to_each_and_a_choice_is_of_all() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    for (name, scale, seen) in [("one", 2.0, true), ("two", 3.0, false), ("g0", 4.0, true)] {
        let at = find(&h.state().doc.scene, name);
        let e = h.state_mut().doc.scene.get_mut(&at).unwrap();
        e.transform.scale = [scale, 1.0, 1.0];
        e.visible = seen;
        e.platforms.n64 = Some(trino_scene::Variant {
            disabled: true,
            scale: (name == "two").then_some([0.5; 3]),
            ..Default::default()
        });
        if name == "two" {
            let mut blocks: Vec<_> = e.blocks().cloned().collect();
            let mut fields = blocks[0].fields.iter_mut();
            let look = fields.find(|f| f.key == "look").unwrap();
            look.value = PropValue::Asset("models/strider".into());
            e.set_blocks(blocks);
        }
    }
    h.state_mut().doc.commit(true);
    let three = ["one", "two", "g0"];
    select(&mut h, &three);
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("the scale of each", &mut |h| {
                press(h, "Uniform scale");
                let scales = three.map(|n| entity(h, n).transform.scale);
                assert_eq!(scales, [[2.0; 3], [3.0; 3], [4.0; 3]]);
            }),
            ("the eye shows all", &mut |h| {
                press(h, "Visible (some are): show all");
                assert_eq!(three.map(|n| entity(h, n).visible), [true; 3]);
                assert!(h.query_by_label("Visible").is_some());
            }),
            ("the look the one shown has", &mut |h| {
                assert_eq!(shows(h, "Prop look"), "\u{2014}");
                press(h, "Prop look");
                h.get_by_label("Search options").type_text("crate");
                h.run_steps(3);
                press(h, "models/crate");
                let crates = PropValue::Asset("models/crate".into());
                assert_eq!(
                    three.map(|n| value(h, n, "look")),
                    [(); 3].map(|()| crates.clone())
                );
            }),
            ("back to the PC look, all of it", &mut |h| {
                press(h, "N64: back to the PC look");
                for n in three {
                    assert_eq!(entity(h, n).platforms, Default::default(), "{n}");
                }
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// "Reset" is there when one of the others is not at the default, though the
/// one shown is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_reset_reaches_the_others() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    select(&mut h, &["one"]);
    ask(&mut h, "Changed Prop speed", "Reset to default");
    ask(&mut h, "Changed light.radius", "Reset to default");
    assert_eq!(value(&h, "one", "speed"), PropValue::F32(1.5));
    let reach = trino_scene::LightComponent::default().radius;
    let sound = |h: &App_, n: &str| entity(h, n).sound.unwrap();
    for (name, path) in [("one", "sounds/jump"), ("two", "sounds/beep")] {
        let at = find(&h.state().doc.scene, name);
        let e = h.state_mut().doc.scene.get_mut(&at).unwrap();
        let mut s = trino_scene::SoundComponent::new(path);
        s.radius = 3.5;
        e.sound = Some(s);
    }
    h.state_mut().doc.commit(true);
    select(&mut h, &["one", "two", "g0"]);
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a field of props", &mut |h| {
                ask(h, "Mixed Prop speed", "Reset to default");
                for n in ["one", "two", "g0"] {
                    assert_eq!(value(h, n, "speed"), PropValue::F32(1.5), "{n}");
                }
            }),
            ("a field of a component", &mut |h| {
                ask(h, "Mixed light.radius", "Reset to default");
                for n in ["one", "two", "g0"] {
                    assert_eq!(entity(h, n).light.unwrap().radius, reach, "{n}");
                }
            }),
            ("a component: each keeps what it names", &mut |h| {
                press(h, "Reset sound to its defaults");
                let new = trino_scene::SoundComponent::new;
                assert_eq!(sound(h, "one"), new("sounds/jump"));
                assert_eq!(sound(h, "two"), new("sounds/beep"));
                assert!(entity(h, "g0").sound.is_none(), "it had none");
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// An element is edited where the others have it, and the list says it when
/// one of them has fewer.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_element_the_others_lack_is_said() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1400.0)) else {
        return;
    };
    // (Three numbers; two.)
    select(&mut h, &["one", "g0"]);
    assert!(
        h.query_by_label_contains("Fewer in the other one")
            .is_some()
    );
    let waits = |h: &App_, n: &str| value(h, n, "waits");
    write_in(&mut h, "Prop waits 0", "7");
    assert_eq!(waits(&h, "one"), PropValue::I32s(vec![7, 2, 3]));
    assert_eq!(waits(&h, "g0"), PropValue::I32s(vec![7, 9]));
    write_in(&mut h, "Prop waits 2", "5");
    assert_eq!(waits(&h, "one"), PropValue::I32s(vec![7, 2, 5]));
    assert_eq!(waits(&h, "g0"), PropValue::I32s(vec![7, 9]));
    select(&mut h, &["one", "two"]);
    assert!(
        h.query_by_label_contains("Fewer in the other one")
            .is_none()
    );
    leave_temp_project(&repo);
}

/// A list is of the scene as it is: an entity made since is there. Enter takes
/// the first that is left, and an entity a name can't reach is refused with
/// the reason.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_reference_is_of_the_scene_as_it_is() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    select(&mut h, &["one"]);
    let door = |h: &App_| value(h, "one", "door");
    press(&mut h, "Prop door");
    h.get_by_label("Search options").type_text("yard");
    h.run_steps(3);
    // (While it is open.)
    let at = find(&h.state().doc.scene, "bare");
    h.state_mut().doc.scene.get_mut(&at).unwrap().name = "back-yard".into();
    h.state_mut().doc.commit(true);
    h.run_steps(4);
    for name in ["back-yard", "yard", "yard/post"] {
        assert!(h.query_all_by_label(name).count() > 0, "{name}");
    }
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(door(&h), PropValue::Entity("back-yard".into()));

    let at = find(&h.state().doc.scene, "gate");
    h.state_mut().doc.scene.get_mut(&at).unwrap().name = "two".into();
    h.state_mut().doc.commit(true);
    h.run_steps(4);
    let to = place(&mut h, "Prop door").center();
    let rows = h.query_all_by_label("two").map(|n| n.rect());
    let second = rows.max_by(|a, b| a.min.y.total_cmp(&b.min.y)).unwrap();
    drag(&mut h, second.center(), to);
    assert_eq!(door(&h), PropValue::Entity("back-yard".into()));
    let log = &h.state().log.entries;
    let says = "another entity is called `two` too";
    assert!(log.iter().any(|l| l.text.contains(says)));

    // So are the rooms a doorway can be between.
    for name in ["hall", "cellar"] {
        let mut e = h.state_mut().doc.scene.own(&at).unwrap();
        (e.name, e.vis) = (name.into(), Some(crate::multi::cell()));
        drop(e);
        assert_eq!(h.state_mut().census().cells, [name]);
    }
    leave_temp_project(&repo);
}

/// An instance written when its part had one block has the fields it changes
/// in another place than one written since: ticked or typed in one, an
/// override reaches the others and what each had of its own stays.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_override_of_an_old_instance_stays() {
    let size = egui::vec2(1600.0, 1400.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, |_, to| {
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        let prefab = r#"(version: 11, root: (name: "lamp", children: [(name: "bulb", blocks: [
            (kind: "lock", fields: [(key: "n", value: I32(4)), (key: "hp", value: I32(1))]),
            (kind: "guard", fields: [(key: "loud", value: Bool(false))])])]))"#;
        std::fs::write(to.join("prefabs/lamp.prefab.ron"), prefab).unwrap();
        let of = |name: &str, x: f32, n: i32| {
            format!(
                r#"(name: "{name}", prefab: Some((path: "prefabs/lamp", overrides: [
                    (target: "bulb", transform: (pos: ({x:?}, 10.0, {x:?})),
                        props: [(key: "n", value: I32({n}))])]))),"#
            )
        };
        let all = [of("a", 0.0, 5), of("b", 45.0, 6)].concat();
        let scene = format!(r#"(version: 14, name: "s", entities: [{all}])"#);
        std::fs::write(to.join("scenes/showcase.scene.ron"), scene).unwrap();
    }) else {
        return;
    };
    select(&mut h, &["a", "b"]);
    let more: Vec<_> = h.get_all_by_label_contains("More").collect();
    more.last().unwrap().click_accesskit();
    drop(more);
    h.run_steps(8);
    let bulb = |h: &App_, name: &str| entity(h, name).prefab.unwrap().overrides.remove(0);
    let n = |h: &App_, name: &str, key: &str| {
        let o = bulb(h, name);
        let block = o.blocks.iter().find(|b| b.kind == "lock");
        let own = block.and_then(|b| b.fields.iter().find(|f| f.key == key));
        let own = own.or(o.props.iter().find(|f| f.key == key));
        own.map(|f| f.value.clone())
    };
    let pos = |h: &App_, name: &str| bulb(h, name).transform.pos.unwrap();
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("ticked", &mut |h| {
                press(h, "Own lock hp");
                for (name, own) in [("a", 5), ("b", 6)] {
                    assert_eq!(n(h, name, "hp"), Some(PropValue::I32(1)), "{name}");
                    assert_eq!(n(h, name, "n"), Some(PropValue::I32(own)), "{name}");
                }
            }),
            ("one axis typed", &mut |h| {
                write_in(h, "position X", "5");
                assert_eq!(pos(h, "a"), [5.0, 10.0, 0.0]);
                assert_eq!(pos(h, "b"), [5.0, 10.0, 45.0]);
            }),
            ("another dragged", &mut |h| {
                let from = place(h, "position Z").center();
                drag(h, from, from + egui::vec2(40.0, 0.0));
                let (a, b) = (pos(h, "a")[2], pos(h, "b")[2]);
                assert!(a > 0.5 && (b - 45.0 - a).abs() < 1e-4, "{a}, {b}");
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// Another mesh, or another prefab, leaves nothing of the old one: not in the
/// one shown, and not in the others.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn another_mesh_or_prefab_leaves_nothing_of_the_old_one() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let pairs = [["one", "two"], ["g0", "g1"]];
    for name in pairs[0] {
        let at = find(&h.state().doc.scene, name);
        let mut m = trino_scene::ModelComponent::new("models/strider");
        m.anim = Some(trino_scene::AnimComponent {
            clip: "walk".into(),
            speed: 1.0,
        });
        h.state_mut().doc.scene.get_mut(&at).unwrap().model = Some(m);
    }
    for name in pairs[1] {
        let at = find(&h.state().doc.scene, name);
        let mut i = trino_scene::PrefabInstance::new("prefabs/tree");
        i.overrides = vec![trino_scene::Override {
            target: "leaves".into(),
            visible: Some(false),
            ..Default::default()
        }];
        h.state_mut().doc.scene.get_mut(&at).unwrap().prefab = Some(i);
    }
    h.state_mut().doc.commit(true);
    let pick = |h: &mut App_, field: &str, name: &str| {
        // (The name of its row may be the same.)
        let list = |h: &App_| {
            let role = egui::accesskit::Role::ComboBox;
            let list = h.get_by_role_and_label(role, field);
            list.scroll_to_me();
            list.rect()
        };
        list(h);
        h.run_steps(30);
        let place = list(h);
        let role = egui::accesskit::Role::ComboBox;
        h.get_by_role_and_label(role, field).click_accesskit();
        h.run_steps(3);
        // (A list of a few has no search box; the name is in the scene too.)
        if h.query_by_label("Search options").is_some() {
            h.get_by_label("Search options").type_text(name);
            h.run_steps(3);
        }
        let far = |r: egui::Rect| (r.center() - place.center()).length();
        let all = h.query_all_by_label_contains(name);
        let near = all.min_by(|a, b| far(a.rect()).total_cmp(&far(b.rect())));
        near.unwrap().click_accesskit();
        h.run_steps(4);
    };
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a mesh", &mut |h| {
                select(h, &pairs[0]);
                pick(h, "Model mesh", "crate");
                for n in pairs[0] {
                    let new = trino_scene::ModelComponent::new("models/crate");
                    assert_eq!(entity(h, n).model, Some(new), "{n}");
                }
            }),
            ("a prefab", &mut |h| {
                select(h, &pairs[1]);
                pick(h, "Source", "prefabs/lamp");
                for n in pairs[1] {
                    let new = trino_scene::PrefabInstance::new("prefabs/lamp");
                    assert_eq!(entity(h, n).prefab, Some(new), "{n}");
                }
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// The marks, the handles and the buttons fit the smallest window.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_inspector_of_several_fits() {
    for size in [egui::vec2(960.0, 600.0), egui::vec2(1600.0, 940.0)] {
        let Some((mut h, _tmp, repo)) = project(size) else {
            return;
        };
        // The longest name there is: a field cuts it.
        let models = &h.state().project.models;
        let long = models.keys().max_by_key(|m| m.len()).unwrap().clone();
        assert!(long.len() > 24, "{long}");
        let at = find(&h.state().doc.scene, "box");
        let e = h.state_mut().doc.scene.get_mut(&at).unwrap();
        e.model.as_mut().unwrap().path = long;
        for names in [
            &["one", "two", "g0", "bare"][..],
            &["box", "one"],
            &["gate", "one"],
        ] {
            select(&mut h, names);
            let what = format!("{names:?} at {size:?}");
            let picture = |i: usize| format!("multi-{}-{}-{i}.png", size.x, names[0]);
            evidence(&mut h, &picture(0));
            crate::layout_audit::assert_clean(&mut h, size, true, &what);
            if names[0] == "box" {
                let only = "Of the 2 selected only this one has it.";
                assert!(h.query_all_by_label(only).count() > 0, "{what}");
            }
            let places = ["Copy the values of transform", "Add component", "  RON"];
            for (i, at) in places.into_iter().enumerate() {
                h.get_by_label_contains(at).scroll_to_me();
                h.run_steps(8);
                evidence(&mut h, &picture(i + 1));
                crate::layout_audit::assert_clean(&mut h, size, true, &format!("{what}, {at}"));
            }
        }
        leave_temp_project(&repo);
    }
}

/// On ten thousand entities a reference opens, is searched and stays open
/// within a frame's time: the names are worked out once, filtered once for
/// what is typed, and the rows in view are all that is laid out. No window.
#[test]
fn a_reference_opens_within_a_frame_on_ten_thousand_entities() {
    use std::cell::RefCell;
    use std::rc::Rc;
    /// The frame that ends an edit or drags one (ADR 0099): 60 a second.
    const FRAME_MS: f32 = 16.0;
    let scene = level(10_000);
    let resolved = trino_scene::resolve(&scene, &Default::default(), 0.0);
    assert_eq!(resolved.items.len(), 10_000);
    let state = Rc::new(RefCell::new((String::new(), pickers::Names::default())));
    let spent = Rc::new(RefCell::new(0.0f32));
    let (now, took) = (state.clone(), spent.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 500.0))
        .build_ui(move |ui| {
            let (name, names) = &mut *now.borrow_mut();
            let choices = pickers::Choices {
                assets: Vec::new(),
                scene: &resolved,
                names,
                prefab_root: None,
                asked: Default::default(),
                place: None,
            };
            let from = busy();
            pickers::entity(ui, name, &choices, "Target");
            let ms = (busy() - from).as_secs_f32() * 1000.0;
            let mut most = took.borrow_mut();
            *most = most.max(ms);
        });
    crate::theme::install(&h.ctx);
    h.run_steps(3);
    use pickers::work::{FILTERS, LISTS, NAMES, ROWS};
    let count = || (NAMES.get(), LISTS.get(), FILTERS.get());
    let mut best = f32::MAX;
    for i in 0..5 {
        NAMES.set(0);
        LISTS.set(0);
        FILTERS.set(0);
        ROWS.set(0);
        *spent.borrow_mut() = 0.0;
        h.get_by_label("Target").click_accesskit();
        h.run_steps(4);
        assert_eq!(count(), (1, 1, 1), "worked out once, on opening ({i})");
        assert!(ROWS.get() < 200, "{} rows laid out", ROWS.get());
        best = best.min(*spent.borrow());
        egui::Popup::close_all(&h.ctx);
        h.run_steps(4);
        state.borrow_mut().1 = Default::default();
    }
    eprintln!("opening a reference on 10,000 entities: {best:.2} ms at most a frame");
    assert!(best < FRAME_MS, "{best} ms in one frame");

    // Opened again on the same scene, the names are there. Typed: filtered
    // once more.
    let open = |h: &mut Harness<'_, ()>| {
        NAMES.set(0);
        LISTS.set(0);
        FILTERS.set(0);
        h.get_by_label("Target").click_accesskit();
        h.run_steps(4);
    };
    open(&mut h);
    egui::Popup::close_all(&h.ctx);
    h.run_steps(4);
    open(&mut h);
    assert_eq!(count(), (0, 1, 1));
    *spent.borrow_mut() = 0.0;
    h.get_by_label("Search options").type_text("part-09876");
    h.run_steps(5);
    assert_eq!(count(), (0, 1, 2));
    assert!(h.query_by_label("group-197/part-09876").is_some());
    let typed = *spent.borrow();
    eprintln!("typing in it: {typed:.2} ms at most a frame");
    // The scene is another one: worked out again, with the words kept.
    state.borrow_mut().1 = Default::default();
    h.run_steps(3);
    assert_eq!(count(), (1, 2, 3));
    assert!(h.query_by_label("group-197/part-09876").is_some());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(state.borrow().0, "group-197/part-09876");
}

/// With thousands selected an idle frame looks at none of them, and an edit
/// of all is within a frame's time.
#[test]
fn a_selection_of_thousands_is_looked_at_once() {
    use crate::multi::{Edit, Watch, alone};
    let mut doc = crate::doc::Doc::scene("x.scene.ron".into(), level(10_000), String::new());
    let mut all = Vec::new();
    doc.scene.walk(|p, _| all.push(p.to_vec()));
    all.retain(|p| p.len() == 2);
    doc.select_many(all);
    let path = doc.sel.active().cloned().unwrap();
    let mut watch = Watch::default();
    let was = alone(&mut doc.scene, &path).unwrap();
    let from = busy();
    let first = watch.mixed(&mut doc, &was);
    let look = busy() - from;
    assert_eq!(first.others, 9_799);
    let again = watch.mixed(&mut doc, &was);
    assert!(
        std::rc::Rc::ptr_eq(&first, &again),
        "nothing changed: not looked at"
    );
    let from = busy();
    doc.scene.get_mut(&path).unwrap().transform.pos[1] = 2.0;
    let mut drag = Edit::of(was);
    drag.moved = true;
    assert!(drag.apply(&mut doc, None).edited);
    let edit = busy() - from;
    eprintln!("9,800 selected: looked at in {look:?}, edited in {edit:?}");
    let y = |doc: &crate::doc::Doc| doc.scene.entities[150].children[3].transform.pos[1];
    assert_eq!(y(&doc), 2.0);
    doc.commit(true);
    let was = alone(&mut doc.scene, &path).unwrap();
    assert!(
        !std::rc::Rc::ptr_eq(&first, &watch.mixed(&mut doc, &was)),
        "edited: again"
    );
    assert!(doc.undo());
    assert_eq!(y(&doc), 0.0);
}
