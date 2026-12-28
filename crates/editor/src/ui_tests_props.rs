//! Headless flows of the Inspector's props whose types need the project's
//! schema (issue #326): enumerations, flags, structures and lists of them,
//! references to a block, curves. Run as [`crate::ui_tests`] says.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use trino_scene::curve::{KeyDef, TangentDef, WrapDef};
use trino_scene::{BlockRef, PropField, PropValue, Scene};

use crate::app::{App, Cmd};
use crate::ui_tests::{find, leave_temp_project, pick, set_value, temp_project_app_with};

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "guard", fields: [
        (key: "mode", default: Enum("walk"), options: ["idle", "walk", "run"], help: "How it goes"),
        (key: "moods", default: Enums([]), options: ["calm", "angry"]),
        (key: "hurt_by", default: Flags(["fire"]), options: ["fire", "ice", "wind"]),
        (key: "eye", default: Struct([]), fields: [
            (key: "range", default: F32(4.0), min: 0.0, max: 9.0, unit: "m"),
            (key: "sees", default: Enum("all"), options: ["none", "all"]),
        ]),
        (key: "stops", default: Structs([]), fields: [
            (key: "at", default: Vec3((0.0, 0.0, 0.0))),
            (key: "wait", default: F32(1.0), min: 0.0, unit: "s"),
        ]),
        (key: "opens", default: Block((entity: "")), block: "door"),
        (key: "shuts", default: Blocks([]), block: "door"),
        (key: "fade", default: Curve((keys: [(time: 0.0, value: 1.0), (time: 1.0, value: 0.0)]))),
    ]),
    (kind: "door", fields: [(key: "n", default: I32(0))]),
])"#;

const SCENE: &str = r#"(version: 14, name: "s", entities: [
    (name: "guard", props: Some((kind: "guard", fields: [
        (key: "mode", value: Enum("walk")),
        (key: "moods", value: Enums([])),
        (key: "hurt_by", value: Flags(["fire"])),
        (key: "eye", value: Struct([(key: "range", value: F32(4.0)), (key: "sees", value: Enum("all"))])),
        (key: "stops", value: Structs([])),
        (key: "opens", value: Block((entity: ""))),
        (key: "shuts", value: Blocks([])),
        (key: "fade", value: Curve((keys: [(time: 0.0, value: 1.0), (time: 1.0, value: 0.0)]))),
    ]))),
    (name: "gate", blocks: [
        (kind: "door", fields: [(key: "n", value: I32(1))]),
        (kind: "guard"),
        (kind: "door", fields: [(key: "n", value: I32(2))]),
    ]),
    (name: "bare"),
    (name: "odd", props: Some((kind: "guard", fields: [
        (key: "mode", value: Enum("fly")),
        (key: "hurt_by", value: Flags(["mud"])),
        (key: "eye", value: Struct([(key: "range", value: F32(20.0)), (key: "rage", value: Bool(true))])),
        (key: "stops", value: Structs([[(key: "wait", value: I32(1))], []])),
        (key: "opens", value: Block((entity: "bare"))),
        (key: "fade", value: Curve((keys: [(time: 1.0, value: 0.0), (time: 1.0, value: 1.0)]))),
    ]))),
])"#;

type App_ = Harness<'static, App>;

fn project(size: egui::Vec2) -> Option<(App_, tempfile::TempDir, std::path::PathBuf)> {
    let made = temp_project_app_with(size, |_, to| {
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        std::fs::write(to.join("scenes/showcase.scene.ron"), SCENE).unwrap();
    });
    made.map(|(mut h, tmp, repo)| {
        select(&mut h, "guard");
        (h, tmp, repo)
    })
}

/// [`pick`] for an item whose name a row of the Hierarchy, on the left, has.
fn pick_entity(h: &mut App_, combo: &str, item: &str) {
    h.get_by_label(combo).click_accesskit();
    h.run_steps(4);
    let all = h.query_all_by_label(item);
    let right = all.max_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x));
    right.unwrap().click_accesskit();
    h.run_steps(4);
}

fn select(h: &mut App_, name: &str) {
    let at = find(&h.state().doc.scene, name);
    h.state_mut().cmds.push(Cmd::Select(Some(at)));
    h.run_steps(4);
}

/// The value of a field of the guard.
fn value(h: &App_, key: &str) -> PropValue {
    let s = &h.state().doc.scene;
    let e = s.get(&find(s, "guard")).unwrap();
    e.block("guard", 0).unwrap().get(key).unwrap().clone()
}

/// What it is, and doing it.
type Step<'a> = (&'a str, &'a mut dyn FnMut(&mut App_));

/// Do each step, then undo them one by one, then do them all again: the scene
/// at every point is the one that was there. What is saved reads back.
fn each_step_is_one_undo(h: &mut App_, steps: &mut [Step]) {
    let mut seen = vec![h.state().doc.scene.clone()];
    for (what, step) in steps.iter_mut() {
        step(h);
        let now = h.state().doc.scene.clone();
        assert_ne!(Some(&now), seen.last(), "{what} changed nothing");
        seen.push(now);
    }
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(3);
    let saved = Scene::load(std::path::Path::new("scenes/showcase.scene.ron")).unwrap();
    assert_eq!(saved.entities, h.state().doc.scene.entities);
    for (i, (what, _)) in steps.iter().enumerate().rev() {
        h.state_mut().cmds.push(Cmd::Undo);
        h.run_steps(3);
        assert_eq!(h.state().doc.scene, seen[i], "undoing: {what}");
    }
    for (i, (what, _)) in steps.iter().enumerate() {
        h.state_mut().cmds.push(Cmd::Redo);
        h.run_steps(3);
        assert_eq!(h.state().doc.scene, seen[i + 1], "again: {what}");
    }
}

fn press(h: &mut App_, label: &str) {
    match h.query_by_label(label) {
        Some(n) => n.click_accesskit(),
        // (An icon goes before a button's words.)
        None => h.get_by_label_contains(label).click_accesskit(),
    }
    h.run_steps(4);
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn choices_flags_and_structures_are_edited() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("a choice", &mut |h| {
                pick(h, "Prop mode", "run");
                assert_eq!(value(h, "mode"), PropValue::Enum("run".into()));
            }),
            ("a choice of a list", &mut |h| {
                press(h, "Add to moods");
                assert_eq!(value(h, "moods"), PropValue::Enums(names(&["calm"])));
            }),
            ("another", &mut |h| {
                pick(h, "Prop moods 0", "angry");
                assert_eq!(value(h, "moods"), PropValue::Enums(names(&["angry"])));
            }),
            ("a flag on", &mut |h| {
                press(h, "Prop hurt_by wind");
                let want = names(&["fire", "wind"]);
                assert_eq!(value(h, "hurt_by"), PropValue::Flags(want));
            }),
            ("one between them: the schema's order", &mut |h| {
                press(h, "Prop hurt_by ice");
                let want = names(&["fire", "ice", "wind"]);
                assert_eq!(value(h, "hurt_by"), PropValue::Flags(want));
            }),
            ("a flag off", &mut |h| {
                press(h, "Prop hurt_by fire");
                let want = names(&["ice", "wind"]);
                assert_eq!(value(h, "hurt_by"), PropValue::Flags(want));
            }),
            ("a number in a structure", &mut |h| {
                set_value(h, "Prop eye range", 6.0);
            }),
            ("a choice in a structure", &mut |h| {
                pick(h, "Prop eye sees", "none");
                let want = vec![
                    PropField::new("range", PropValue::F32(6.0)),
                    PropField::new("sees", PropValue::Enum("none".into())),
                ];
                assert_eq!(value(h, "eye"), PropValue::Struct(want));
            }),
        ],
    );
    leave_temp_project(&repo);
}

/// The acceptance of issue #326: a list of structures is extended, reordered
/// and cleared, each a step to undo.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_list_of_structures_is_extended_reordered_and_cleared() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    // The waits of the stops, in order: which one is which.
    fn waits(h: &App_) -> Vec<f32> {
        let PropValue::Structs(l) = value(h, "stops") else {
            panic!("a list")
        };
        let wait = |g: &Vec<PropField>| {
            assert_eq!((g.len(), g[0].key.as_str()), (2, "at"), "every field");
            match g[1].value {
                PropValue::F32(v) => v,
                _ => panic!("{g:?}"),
            }
        };
        l.iter().map(wait).collect()
    }
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("the first", &mut |h| press(h, "Add to stops")),
            ("its wait", &mut |h| set_value(h, "Prop stops 0 wait", 5.0)),
            ("a second", &mut |h| {
                press(h, "Add to stops");
                assert_eq!(waits(h), [5.0, 1.0], "a new one is the schema's");
            }),
            ("its place", &mut |h| {
                set_value(h, "Prop stops 1 at Y", 3.0);
                let PropValue::Structs(l) = value(h, "stops") else {
                    panic!("a list")
                };
                assert_eq!(l[1][0].value, PropValue::Vec3([0.0, 3.0, 0.0]));
                assert_eq!(l[0][0].value, PropValue::Vec3([0.0; 3]));
            }),
            ("a third", &mut |h| press(h, "Add to stops")),
            ("its wait", &mut |h| {
                set_value(h, "Prop stops 2 wait", 7.0);
                assert_eq!(waits(h), [5.0, 1.0, 7.0]);
            }),
            ("the last goes up", &mut |h| {
                press(h, "Move up Prop stops 2");
                assert_eq!(waits(h), [5.0, 7.0, 1.0]);
            }),
            ("the first goes down", &mut |h| {
                press(h, "Move down Prop stops 0");
                assert_eq!(waits(h), [7.0, 5.0, 1.0]);
            }),
            ("the one between goes", &mut |h| {
                press(h, "Remove Prop stops 1");
                assert_eq!(waits(h), [7.0, 1.0]);
            }),
            ("all go", &mut |h| {
                press(h, "Clear stops");
                assert_eq!(waits(h), [0.0; 0]);
            }),
        ],
    );
    assert!(h.query_by_label("Clear stops").is_none(), "nothing left");
    leave_temp_project(&repo);
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_block_is_pointed_at_and_a_curve_is_edited() {
    let Some((mut h, _tmp, repo)) = project(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    let gate = |nth| BlockRef {
        entity: "gate".into(),
        nth,
    };
    fn keys(h: &App_) -> Vec<KeyDef> {
        match value(h, "fade") {
            PropValue::Curve(c) => c.keys,
            other => panic!("{other:?}"),
        }
    }
    // Only blocks of the schema's kind are offered.
    press(&mut h, "Prop opens");
    assert!(h.query_by_label("gate #2").is_some());
    for not in ["gate #3", "guard", "bare"] {
        let popup = h.query_all_by_label(not).filter(|n| {
            n.accesskit_node().role() == egui::accesskit::Role::Button
                && n.rect().min.x > h.get_by_label("Prop opens").rect().min.x - 4.0
        });
        assert_eq!(popup.count(), 0, "{not}");
    }
    press(&mut h, "Prop opens");
    each_step_is_one_undo(
        &mut h,
        &mut [
            ("the second door", &mut |h| {
                pick(h, "Prop opens", "gate #2");
                assert_eq!(value(h, "opens"), PropValue::Block(gate(1)));
            }),
            ("a list's", &mut |h| press(h, "Add to shuts")),
            ("the first door", &mut |h| {
                pick_entity(h, "Prop shuts 0", "gate");
                assert_eq!(value(h, "shuts"), PropValue::Blocks(vec![gate(0)]));
            }),
            ("none", &mut |h| {
                pick(h, "Prop opens", "(none)");
                assert_eq!(value(h, "opens"), PropValue::Block(BlockRef::default()));
            }),
            ("a key's value", &mut |h| {
                set_value(h, "Prop fade 1 value", 0.5);
                assert_eq!(keys(h)[1].value, 0.5);
            }),
            ("a new key", &mut |h| {
                press(h, "Add a key to fade");
                let k = keys(h);
                assert_eq!((k.len(), k[2].time, k[2].value), (3, 2.0, 0.5));
            }),
            ("a slope", &mut |h| {
                pick(h, "Prop fade 1 out", "Slope");
                assert_eq!(keys(h)[1].out, TangentDef::Slope(0.0));
            }),
            ("how steep", &mut |h| {
                set_value(h, "Prop fade 1 out slope", -2.0);
                assert_eq!(keys(h)[1].out, TangentDef::Slope(-2.0));
            }),
            ("a step", &mut |h| {
                pick(h, "Prop fade 2 in", "Step");
                assert_eq!(keys(h)[2].in_tangent, TangentDef::Step);
            }),
            ("a loop", &mut |h| {
                pick(h, "Prop fade after", "Loop");
                let PropValue::Curve(c) = value(h, "fade") else {
                    panic!("a curve")
                };
                assert_eq!((c.pre, c.post), (WrapDef::Clamp, WrapDef::Loop));
            }),
            ("a key goes", &mut |h| {
                press(h, "Remove key 0 of fade");
                assert_eq!(
                    keys(h).iter().map(|k| k.time).collect::<Vec<_>>(),
                    [1.0, 2.0]
                );
            }),
        ],
    );
    // What the bake says of it is what the Inspector wrote.
    let baked = h.state().resolved.props.iter();
    let shuts = baked.flat_map(|n| &n.fields).find(|f| f.key == "shuts");
    let Some(PropValue::Blocks(to)) = shuts.map(|f| &f.value) else {
        panic!("no list")
    };
    assert_eq!(to[0].entity, 1, "the gate's first block, after the guard's");
    leave_temp_project(&repo);
}

/// What the schema refuses is shown as it is, with why, and looking writes
/// nothing; every widget fits, at the smallest window too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_new_types_fit_and_say_what_is_wrong() {
    for size in [egui::vec2(960.0, 600.0), egui::vec2(1600.0, 940.0)] {
        let Some((mut h, _tmp, repo)) = project(size) else {
            return;
        };
        for _ in 0..2 {
            press(&mut h, "Add to stops");
        }
        press(&mut h, "Add to shuts");
        let loaded = h.state().doc.scene.clone();
        for (name, rows) in [
            ("guard", ["Prop mode", "Clear stops", "Add a key to fade"]),
            ("odd", ["Prop mode", "Clear stops", "Add a key to fade"]),
        ] {
            select(&mut h, name);
            for row in rows {
                let at = match h.query_by_label(row) {
                    Some(n) => n,
                    None => h.get_by_label_contains(row),
                };
                at.scroll_to_me();
                h.run_steps(8);
                let what = format!("{name} at {row}, {size:?}");
                crate::layout_audit::assert_clean(&mut h, size, true, &what);
            }
        }
        for said in [
            "`mode` is `fly`, which is not one of the schema's options",
            "`hurt_by` is `mud`, which is not one of the schema's options",
            "`eye.range` is 20 m, out of the schema's range",
            "`eye.rage` is not a field of `eye`",
            "`stops[0].wait` is i32, but the schema has it as f32",
            "is not after key 0",
        ] {
            assert!(
                h.query_all_by_label_contains(said).next().is_some(),
                "{said}"
            );
        }
        assert_eq!(h.state().doc.scene, loaded, "nothing written by looking");
        leave_temp_project(&repo);
    }
}
