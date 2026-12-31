//! What a prefab instance changes, with a pointer and a keyboard (issue #334,
//! ADR 0103): a part edited where it is seen, the list of what is changed,
//! parts taken out and put in. What an override is and does has its tests in
//! `trino-scene` (`tests/prefab_*.rs`).
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui::{self, Key, Modifiers, Pos2, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_core::Vec3;
use trino_scene::{Entity, Override, Prefab, PrefabInstance, Scene};

use crate::app::{App, AssetSel, Cmd};
use crate::parts::PARTS;
use crate::tools::gizmo::Gizmo;
use crate::ui_tests::{click, evidence, leave_temp_project, set_value, temp_project_app_with};
use crate::ui_tests_tools::{WIDE, crate_at, drag, proj};
use crate::viewport::AssetPayload;

type Window = Harness<'static, App>;

const STAND: &str = "prefabs/stand";
const LEFT: [usize; 1] = [0];
const RIGHT: [usize; 1] = [1];

fn with(mut e: Entity, children: Vec<Entity>) -> Entity {
    e.children = children;
    e
}

/// `stand(post(flag) cap)`, crates one above the other.
fn stand() -> Prefab {
    let post = with(
        crate_at("post", [0.0, 0.0, 0.0]),
        vec![crate_at("flag", [0.0, 0.0, 1.5])],
    );
    let cap = crate_at("cap", [0.0, 1.5, 0.0]);
    Prefab::new(with(Entity::new("stand"), vec![post, cap]))
}

fn instance(name: &str, of: &str, x: f32) -> Entity {
    let mut e = Entity::new(name).at([x, 0.0, 0.0]);
    e.prefab = Some(PrefabInstance::new(of));
    e
}

/// `left(pet) right`, two stands, and a crate `free`.
fn scene() -> Vec<Entity> {
    let left = with(
        instance("left", STAND, -3.0),
        vec![crate_at("pet", [-1.5, 0.0, 0.0])],
    );
    let free = crate_at("free", [0.0, 0.0, -2.0]);
    vec![left, instance("right", STAND, 3.0), free]
}

fn file_of(logical: &str) -> String {
    format!("{logical}.prefab.ron")
}

/// The editor on a scene of `entities`, in a project with these prefabs.
fn editor(
    entities: Vec<Entity>,
    prefabs: &[(&str, String)],
) -> Option<(Window, tempfile::TempDir, std::path::PathBuf)> {
    let mut scene = Scene::new("overrides");
    scene.entities = entities;
    let (mut h, tmp, repo) = temp_project_app_with(WIDE, |_, project| {
        std::fs::write(project.join(file_of(STAND)), stand().to_ron()).unwrap();
        for (logical, text) in prefabs {
            std::fs::write(project.join(file_of(logical)), text).unwrap();
        }
        std::fs::write(project.join("scenes/showcase.scene.ron"), scene.to_ron()).unwrap();
    })?;
    h.state_mut().scene_view.cam = crate::gizmo::OrbitCam::default();
    h.run_steps(6);
    assert_eq!(h.state().doc.scene.name, "overrides");
    // (An instance starts folded.)
    h.state_mut().expanded.insert(LEFT.to_vec());
    h.run_steps(2);
    Some((h, tmp, repo))
}

fn run(h: &mut Window, cmd: Cmd) -> Vec<String> {
    let from = h.state().log.entries.len();
    h.state_mut().cmds.push(cmd);
    h.run_steps(3);
    let said = h.state().log.entries.iter().skip(from);
    said.map(|l| l.text.clone()).collect()
}

fn said(lines: &[String], what: &str) {
    assert!(lines.iter().any(|l| l.contains(what)), "{what}: {lines:?}");
}

/// The rows of the Hierarchy with this label, from the top.
fn rows(h: &Window, label: &str) -> Vec<Rect> {
    let all = h.query_all_by_label(label).map(|n| n.rect());
    let mut all: Vec<Rect> = all
        .filter(|r| r.max.x < 420.0 && r.min.y > 100.0 && r.height() > 20.0)
        .collect();
    all.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
    all
}

fn press_at(h: &mut Window, at: Pos2, button: egui::PointerButton, held: Modifiers) {
    h.input_mut().modifiers = held;
    h.hover_at(at);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: held,
        });
        h.run_steps(1);
    }
    h.input_mut().modifiers = Modifiers::NONE;
    h.run_steps(2);
}

fn click_at(h: &mut Window, at: Pos2) {
    press_at(h, at, egui::PointerButton::Primary, Modifiers::NONE);
}

fn click_row(h: &mut Window, label: &str) {
    let at = *rows(h, label)
        .first()
        .unwrap_or_else(|| panic!("no `{label}`"));
    click_at(h, at.center());
}

fn undo(h: &mut Window) {
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
}

fn redo(h: &mut Window) {
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(3);
}

fn part(instance: &[usize], at: &[usize]) -> Vec<usize> {
    [instance, &[PARTS], at].concat()
}

fn overrides(h: &Window, instance: &[usize]) -> Vec<Override> {
    let e = h.state().doc.scene.get(instance).unwrap();
    e.prefab.as_ref().unwrap().overrides.clone()
}

/// The prefab an instance is one of.
fn source(h: &Window, instance: &[usize]) -> String {
    let e = h.state().doc.scene.get(instance).unwrap();
    e.prefab.as_ref().unwrap().path.clone()
}

/// What an instance changes, as the list says it.
fn changes(h: &Window, instance: &[usize]) -> Vec<String> {
    let e = h.state().doc.scene.get(instance).unwrap();
    let all = e.prefab.as_ref().unwrap().changes();
    all.iter().map(|c| c.to_string()).collect()
}

/// Where in the world the item of a part is drawn, and in how many items of
/// that name.
fn drawn(h: &Window, name: &str) -> Vec<[f32; 3]> {
    let items = &h.state().resolved.items;
    let named = items.iter().filter(|i| i.name.ends_with(name));
    named
        .map(|i| {
            let p = crate::gizmo::translation(&i.matrix);
            [p.x, p.y, p.z]
        })
        .collect()
}

/// A row of the Hierarchy leads to a part; the Inspector's controls change it
/// in that instance alone, one step each; the prefab and the other instance
/// stay.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_is_edited_in_its_instance() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let file = std::fs::read_to_string(file_of(STAND)).unwrap();
    click_row(&mut h, "cap, a part");
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[1])));
    assert!(h.query_by_label_contains("A part of left").is_some());

    set_value(&mut h, "Position Y", 2.25);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    assert!(overrides(&h, &RIGHT).is_empty());
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 2.25, 0.0], [3.0, 1.5, 0.0]]);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[1])));
    assert_eq!(rows(&h, "cap, a part changed here").len(), 1);
    evidence(&mut h, "overrides-part.png");
    let after = h.state().doc.scene.clone();
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[1])));
    redo(&mut h);
    assert!(h.state().doc.scene == after);

    // The eye of its row, as an entity's.
    click(&mut h, "Hide cap");
    let hidden = overrides(&h, &LEFT);
    assert_eq!((hidden.len(), hidden[0].visible), (1, Some(false)));
    undo(&mut h);
    assert!(h.state().doc.scene == after);

    // What an instance can say nothing of is there to read, and stays.
    h.state_mut().cmds.push(Cmd::Rename);
    h.run_steps(3);
    assert!(h.state().renaming.is_none());
    assert!(h.state().doc.scene == after);
    let said_so = h.state().log.entries.iter().any(|l| {
        l.text.contains("`cap` is a part of `prefabs/stand`") && l.text.contains("in the prefab")
    });
    assert!(said_so);

    assert_eq!(std::fs::read_to_string(file_of(STAND)).unwrap(), file);
    leave_temp_project(&repo);
}

/// In the Scene view a click takes the instance, the next one the part under
/// it; the handles move the part in its instance; Escape's way out is the
/// link in the Inspector.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_is_clicked_and_moved_in_the_view() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    // (Beside the handles of what is selected: a click on one is no click.)
    let on = |h: &Window, x: f32, y: f32| proj(h).project(Vec3::new(x + 0.3, y, 0.0)).unwrap();
    let cap = on(&h, -3.0, 2.2);
    click_at(&mut h, cap);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(LEFT.to_vec()));
    click_at(&mut h, cap);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[1])));
    // Another part of it, and of the other instance: first the instance.
    let post = on(&h, -3.0, 0.3);
    click_at(&mut h, post);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[0])));
    let other = on(&h, 3.0, 2.2);
    click_at(&mut h, other);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(RIGHT.to_vec()));
    // With Ctrl it is the instance that joins or leaves.
    press_at(
        &mut h,
        other,
        egui::PointerButton::Primary,
        Modifiers::COMMAND,
    );
    assert_eq!(h.state().doc.sel.active().cloned(), None);

    click_at(&mut h, cap);
    click_at(&mut h, cap);
    h.key_press(Key::W);
    h.run_steps(2);
    let proj = proj(&h);
    let g = Gizmo::new(
        &proj,
        Vec3::new(-3.0, 1.5, 0.0),
        crate::tools::group::Frame::WORLD,
    );
    let along = |k: f32| proj.project(Vec3::new(-3.0 + g.len * k, 1.5, 0.0)).unwrap();
    drag(&mut h, &[along(0.7), along(0.9), along(1.2)]);
    let moved = overrides(&h, &LEFT);
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].target, "cap");
    let pos = moved[0].transform.pos.unwrap();
    assert!(
        pos[0] > 0.2 && pos[1] == 1.5 && pos[2].abs() < 1e-4,
        "{pos:?}"
    );
    assert!(overrides(&h, &RIGHT).is_empty());
    evidence(&mut h, "overrides-moved.png");
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");

    click(&mut h, "A part of left");
    assert_eq!(h.state().doc.sel.active().cloned(), Some(LEFT.to_vec()));
    leave_temp_project(&repo);
}

/// A part selected and nothing done to it costs no work of the prefab: the
/// document and the library stay the ones they are, frame after frame.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_selected_part_changes_nothing_by_itself() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "cap, a part");
    h.run_steps(4);
    let of = |h: &Window| (h.state().doc.rev(), h.state().lib.rev());
    let (was, opened) = (of(&h), h.state().parts.unpacked);
    h.run_steps(10);
    assert_eq!(of(&h), was);
    assert_eq!(
        h.state().parts.unpacked,
        opened,
        "kept from the first frame"
    );
    assert!(!h.state().doc.can_undo());
    leave_temp_project(&repo);
}

/// The list says what each part changes; one thing is taken back and the rest
/// stays; one is given to the prefab and the rest stays on the instance, the
/// other instance follows; an undo puts file, prefab and instance back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn one_change_is_applied_or_reverted_and_the_others_stay() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let file = || std::fs::read_to_string(file_of(STAND)).unwrap();
    let old = file();
    click_row(&mut h, "cap, a part");
    set_value(&mut h, "Position Y", 2.0);
    set_value(&mut h, "Scale X", 0.5);
    run(&mut h, Cmd::Select(Some(part(&LEFT, &[0]))));
    set_value(&mut h, "Position X", 0.25);
    run(&mut h, Cmd::Select(Some(LEFT.to_vec())));
    let all = ["cap: position", "cap: scale", "post: position"];
    assert_eq!(changes(&h, &LEFT), all);
    evidence(&mut h, "overrides-list.png");

    let three = h.state().doc.scene.clone();
    click(&mut h, "Revert scale of cap");
    assert_eq!(changes(&h, &LEFT), [all[0], all[2]]);
    undo(&mut h);
    assert!(h.state().doc.scene == three, "one step");

    click(&mut h, "Apply position of cap");
    assert_eq!(changes(&h, &LEFT), all[1..]);
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 2.0, 0.0], [3.0, 2.0, 0.0]]);
    let new = file();
    assert!(new != old);
    let cap = &h.state().lib.prefabs[STAND].root.children[1];
    assert_eq!((cap.transform.pos[1], cap.transform.scale[0]), (2.0, 1.0));

    undo(&mut h);
    assert!(h.state().doc.scene == three, "one step");
    assert_eq!(file(), old);
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 2.0, 0.0], [3.0, 1.5, 0.0]]);
    redo(&mut h);
    assert_eq!(
        (changes(&h, &LEFT), file()),
        (
            all[1..].iter().map(|s| s.to_string()).collect(),
            new.clone()
        )
    );

    // The prefab written by something else since: an undo leaves it alone.
    let theirs = new.replace("stand", "stood");
    std::fs::write(file_of(STAND), &theirs).unwrap();
    h.run_steps(12);
    undo(&mut h);
    assert!(h.state().doc.scene == three);
    assert_eq!(file(), theirs);
    // (Among the last: the watcher and the bake say lines of their own.)
    let last = h.state().log.entries.iter().rev().take(8);
    let last: Vec<&str> = last.map(|l| l.text.as_str()).collect();
    let said = last.iter().any(|l| l.contains("stays as it is"));
    assert!(said, "{last:?}");
    leave_temp_project(&repo);
}

/// All of them at once, both ways; and what no part takes any more is said.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn all_changes_are_applied_or_reverted() {
    let mut entities = scene();
    let says = entities[0].prefab.as_mut().unwrap();
    says.overrides = vec![
        Override {
            target: "cap".into(),
            tint: Some([255, 0, 0, 255]),
            visible: Some(false),
            ..Default::default()
        },
        Override {
            target: "chimney".into(),
            visible: Some(false),
            ..Default::default()
        },
    ];
    let Some((mut h, _tmp, repo)) = editor(entities, &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    run(&mut h, Cmd::Select(Some(LEFT.to_vec())));
    let stale = h
        .query_all_by_label_contains("`chimney` is not in the prefab")
        .count();
    assert!(stale > 0, "the stale one is said");
    click(&mut h, "Revert all");
    assert!(overrides(&h, &LEFT).is_empty());
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    let old = std::fs::read_to_string(file_of(STAND)).unwrap();
    click(&mut h, "Apply all");
    assert!(changes(&h, &LEFT).is_empty(), "{:?}", changes(&h, &LEFT));
    let cap = h.state().lib.prefabs[STAND].root.children[1].clone();
    assert!(!cap.visible && cap.model.unwrap().tint == Some([255, 0, 0, 255]));
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert_eq!(std::fs::read_to_string(file_of(STAND)).unwrap(), old);
    assert!(h.state().lib.prefabs[STAND].root.children[1].visible);
    leave_temp_project(&repo);
}

/// Delete takes a part out of its instance, and the list or the Hierarchy puts
/// it back; what is created or dropped under a part is the instance's.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn parts_are_taken_out_and_put_in() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    click_row(&mut h, "post, a part");
    h.key_press(Key::Delete);
    h.run_steps(4);
    let gone = overrides(&h, &LEFT);
    assert_eq!(
        (gone.len(), gone[0].target.as_str(), gone[0].removed),
        (1, "post", true)
    );
    assert_eq!(drawn(&h, "stand/post"), [[3.0, 0.0, 0.0]]);
    assert_eq!(rows(&h, "post, removed here").len(), 1);
    evidence(&mut h, "overrides-removed.png");
    let without = h.state().doc.scene.clone();
    click(&mut h, "Put post back");
    assert!(h.state().doc.scene == before);
    undo(&mut h);
    assert!(h.state().doc.scene == without, "putting it back is a step");
    run(&mut h, Cmd::Select(Some(LEFT.to_vec())));
    click(&mut h, "Revert removed of post");
    assert!(h.state().doc.scene == before);
    undo(&mut h);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo());

    // An entity of the scene dropped on a part.
    let from = rows(&h, "free")[0].center();
    let to = rows(&h, "cap, a part")[0].center();
    drag(&mut h, &[from, from + (to - from) * 0.5, to]);
    let added = overrides(&h, &LEFT);
    assert_eq!((added.len(), added[0].target.as_str()), (1, "cap"));
    assert_eq!(added[0].added[0].name, "free");
    assert_eq!(h.state().doc.scene.entities.len(), 2);
    assert_eq!(rows(&h, "free, added here").len(), 1);
    // (A drop keeps the numbers an entity has, under its new parent.)
    assert_eq!(drawn(&h, "free"), [[-3.0, 1.5, -2.0]]);
    evidence(&mut h, "overrides-added.png");
    // It is the instance's own: wholly editable, and deleted like any entity.
    click_row(&mut h, "free, added here");
    set_value(&mut h, "Position Y", 5.0);
    assert_eq!(overrides(&h, &LEFT)[0].added[0].transform.pos[1], 5.0);
    h.key_press(Key::Delete);
    h.run_steps(4);
    assert!(overrides(&h, &LEFT).is_empty());
    for _ in 0..3 {
        undo(&mut h);
    }
    assert!(h.state().doc.scene == before);

    // One created with a part selected is under it.
    click_row(&mut h, "cap, a part");
    let id = Cmd::CreateEmpty(true);
    run(&mut h, id);
    let added = overrides(&h, &LEFT);
    assert_eq!((added.len(), added[0].added.len()), (1, 1));
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    leave_temp_project(&repo);
}

const RED: &str = "prefabs/red-stand";
const RED_TINT: trino_core::Color = trino_core::Color::rgba(255, 0, 0, 255);
const RED_TEXT: &str = "// The red one.\n(\n    version: 14,\n    base: (\n        path: \
     \"prefabs/stand\",\n        overrides: [\n            // its cap\n            (target: \
     \"cap\", tint: Some((255, 0, 0, 255))),\n        ],\n    ),\n)\n";

fn red() -> [(&'static str, String); 1] {
    [(RED, RED_TEXT.to_string())]
}

fn text(logical: &str) -> String {
    std::fs::read_to_string(file_of(logical)).unwrap()
}

/// `left` is one of the variant, `right` one of its base.
fn both() -> Vec<Entity> {
    vec![instance("left", RED, -3.0), instance("right", STAND, 3.0)]
}

/// A variant opens as what it changes in its base: its parts are edited like
/// an instance's, a save keeps the file's comments and the rest of the base
/// out of it, and its instances follow.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_variant_is_opened_edited_and_saved() {
    let Some((mut h, _tmp, repo)) = editor(both(), &red()) else {
        return;
    };
    let base = text(STAND);
    run(&mut h, Cmd::EditPrefab(RED.into()));
    assert!(h.state().doc.is_variant() && !h.state().doc.dirty());
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[])));
    assert!(h.query_by_label("a variant of prefabs/stand").is_some());
    click_row(&mut h, "cap, a part changed here");
    set_value(&mut h, "Position Y", 2.5);
    assert_eq!(changes(&h, &[0]), ["cap: tint", "cap: position"]);
    undo(&mut h);
    assert!(!h.state().doc.dirty());
    redo(&mut h);
    // Its own row: what it changes, and nothing else to edit.
    click_row(&mut h, "red-stand");
    assert_eq!(h.state().doc.sel.active().cloned(), Some(vec![0]));
    assert!(h.query_by_label("Position Y").is_none());
    assert!(h.query_by_label("Revert position of cap").is_some());
    evidence(&mut h, "overrides-variant.png");

    // What is asked of the whole is asked of the root of its parts.
    run(&mut h, Cmd::CreateEmpty(true));
    let e = h.state().doc.scene.entities[0].clone();
    assert!(e.children.is_empty(), "nothing the file has no place for");
    assert_eq!(e.prefab.unwrap().overrides[1].added.len(), 1);
    undo(&mut h);
    // So is what is dropped on its row, or put nowhere in particular.
    let model = || AssetPayload::Model("models/crate".into());
    let bag = Box::new(Entity::new("bag"));
    let nowhere = Cmd::Create {
        parent: None,
        entity: bag,
    };
    for (put, name) in [
        (Cmd::AddAssetUnder(model(), vec![0]), "crate"),
        (nowhere, "bag"),
    ] {
        run(&mut h, put);
        let e = h.state().doc.scene.entities[0].clone();
        assert!(e.children.is_empty());
        let says = e.prefab.unwrap().overrides;
        let root = says.iter().find(|o| o.target.is_empty()).unwrap();
        assert_eq!(root.added[0].name, name);
        undo(&mut h);
    }
    let edited = h.state().doc.scene.clone();
    let deleted = run(&mut h, Cmd::Delete(vec![0]));
    said(&deleted, "the prefab root cannot be deleted");
    said(&run(&mut h, Cmd::Duplicate(vec![0])), "not its root");
    said(&run(&mut h, Cmd::Unpack(vec![0])), "not unpacked");
    let moved = Cmd::Move {
        paths: vec![part(&LEFT, &[1])],
        to: None,
        at: usize::MAX,
    };
    said(&run(&mut h, moved), "a single root");
    assert!(h.state().doc.scene == edited);

    run(&mut h, Cmd::Save);
    let saved = text(RED);
    assert!(saved.contains("// The red one.") && saved.contains("// its cap"));
    assert!(saved.contains("2.5") && !saved.contains("root:"), "{saved}");
    run(&mut h, Cmd::ExitPrefab);
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 2.5, 0.0], [3.0, 1.5, 0.0]]);
    assert_eq!(text(STAND), base);
    leave_temp_project(&repo);
}

/// A variant's handles move the root of its parts, and a click in the view
/// takes a part at once.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_variant_is_worked_on_in_the_view() {
    let Some((mut h, _tmp, repo)) = editor(both(), &red()) else {
        return;
    };
    run(&mut h, Cmd::EditPrefab(RED.into()));
    h.state_mut().scene_view.cam = crate::gizmo::OrbitCam::default();
    run(&mut h, Cmd::Select(None));
    let cap = proj(&h).project(Vec3::new(0.3, 2.2, 0.0)).unwrap();
    click_at(&mut h, cap);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[1])));

    run(&mut h, Cmd::Select(Some(vec![0])));
    h.key_press(Key::W);
    h.run_steps(2);
    let proj = proj(&h);
    let g = Gizmo::new(&proj, Vec3::ZERO, crate::tools::group::Frame::WORLD);
    let along = |k: f32| proj.project(Vec3::new(g.len * k, 0.0, 0.0)).unwrap();
    drag(&mut h, &[along(0.7), along(0.9), along(1.2)]);
    assert_eq!(changes(&h, &[0]), ["cap: tint", "position"]);
    let e = &h.state().doc.scene.entities[0];
    assert_eq!(e.transform, trino_scene::Transform::default());
    assert_eq!(h.state().doc.sel.active().cloned(), Some(vec![0]));
    undo(&mut h);
    assert!(
        !h.state().doc.dirty() && !h.state().doc.can_undo(),
        "one step"
    );
    leave_temp_project(&repo);
}

/// The acceptance line of issue #334: a variant follows a change to its base,
/// on screen, in all it does not change: in its instances, and in its own
/// document while that is open.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_variant_follows_a_change_to_its_base() {
    let Some((mut h, _tmp, repo)) = editor(both(), &red()) else {
        return;
    };
    let red_cap = |h: &Window| {
        let items = &h.state().resolved.items;
        let cap = items
            .iter()
            .find(|i| i.name.ends_with("red-stand/stand/cap") || i.name == "left/stand/cap");
        cap.unwrap().params.tint
    };
    assert_eq!(red_cap(&h), RED_TINT);
    // Its base edited in the editor, and saved.
    run(&mut h, Cmd::EditPrefab(STAND.into()));
    run(&mut h, Cmd::Select(Some(vec![0, 1])));
    set_value(&mut h, "Position Y", 3.0);
    run(&mut h, Cmd::ExitPrefab);
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 3.0, 0.0], [3.0, 3.0, 0.0]]);
    assert_eq!(red_cap(&h), RED_TINT, "what it changes is its own");
    assert_eq!(text(RED), RED_TEXT, "and its file has not changed");
    // An instance's change given to the base.
    h.state_mut().expanded.insert(RIGHT.to_vec());
    h.run_steps(2);
    let right = rows(&h, "cap, a part")[1].center();
    press_at(&mut h, right, egui::PointerButton::Primary, Modifiers::NONE);
    let right = h.state().doc.sel.active().cloned().unwrap();
    assert_eq!(right, part(&RIGHT, &[1]));
    set_value(&mut h, "Position Y", 4.0);
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 3.0, 0.0], [3.0, 4.0, 0.0]]);
    click(&mut h, "Apply position of cap");
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 4.0, 0.0], [3.0, 4.0, 0.0]]);
    // The base's file written by something else, the variant open.
    run(&mut h, Cmd::EditPrefab(RED.into()));
    let mut there = Prefab::from_ron(&text(STAND)).unwrap();
    there.root.children[1].transform.pos[1] = 5.0;
    std::fs::write(file_of(STAND), there.to_ron()).unwrap();
    for _ in 0..100 {
        if drawn(&h, "stand/cap") == [[0.0, 5.0, 0.0]] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.run_steps(1);
    }
    assert_eq!(drawn(&h, "stand/cap"), [[0.0, 5.0, 0.0]]);
    assert_eq!(red_cap(&h), RED_TINT);
    assert!(!h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// From an instance with changes, which is then one of the variant; and from
/// a prefab in Assets. A name taken is refused and nothing changes.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn variants_are_created() {
    let mut entities = scene();
    let says = entities[0].prefab.as_mut().unwrap();
    says.overrides.push(Override {
        target: "cap".into(),
        tint: Some([0, 0, 255, 255]),
        ..Default::default()
    });
    let Some((mut h, _tmp, repo)) = editor(entities, &red()) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let at = rows(&h, "left")[0].center();
    press_at(&mut h, at, egui::PointerButton::Secondary, Modifiers::NONE);
    click(&mut h, "Create variant…");
    evidence(&mut h, "overrides-create-variant.png");
    click(&mut h, "Create");
    let left = h.state().doc.scene.entities[0].prefab.clone().unwrap();
    assert_eq!(left, PrefabInstance::new("prefabs/stand-variant"));
    let made = Prefab::from_ron(&text("prefabs/stand-variant")).unwrap();
    let base = made.base.unwrap();
    assert_eq!((&*base.path, base.overrides.len()), (STAND, 1));
    assert_eq!(base.overrides[0].tint, Some([0, 0, 255, 255]));
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 1.5, 0.0], [3.0, 1.5, 0.0]]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    // (The prefab stays, as one made of an entity does.)
    assert!(h.state().lib.prefabs.contains_key("prefabs/stand-variant"));

    run(&mut h, Cmd::SelectAsset(AssetSel::Prefab(RED.into())));
    click(&mut h, "Create variant…");
    click(&mut h, "Create");
    let made = Prefab::from_ron(&text("prefabs/red-stand-variant")).unwrap();
    assert_eq!(made.base, Some(PrefabInstance::new(RED)));
    let shown = Some(AssetSel::Prefab("prefabs/red-stand-variant".into()));
    assert!(h.state().asset_sel == shown);
    assert!(h.state().doc.scene == before);

    let of = crate::app::VariantOf::Instance(LEFT.to_vec());
    let twice = run(&mut h, Cmd::MakeVariant(of, "red-stand".into()));
    said(&twice, "prefabs/red-stand already exists");
    assert!(h.state().doc.scene == before);
    assert_eq!(text(RED), RED_TEXT);
    leave_temp_project(&repo);
}

/// A prefab is not put inside itself, however many prefabs down, and the
/// person is told which one has it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_circle_is_refused() {
    let Some((mut h, _tmp, repo)) = editor(both(), &red()) else {
        return;
    };
    let add = |l: &str| Cmd::AddAsset(AssetPayload::Prefab(l.into()), None);
    let left = [vec![0]];
    let clip = trino_scene::clip::Clip::of(
        &h.state().doc.scene,
        &left,
        trino_scene::clip::Refs::Scene,
        &h.state().lib,
    );
    run(&mut h, Cmd::EditPrefab(STAND.into()));
    let circle = "`prefabs/red-stand` has `prefabs/stand` in it, or comes from it";
    said(&run(&mut h, add(RED)), circle);
    let paste = Cmd::PasteEntities(Box::new(clip));
    said(&run(&mut h, paste), circle);
    said(&run(&mut h, add(STAND)), "a prefab cannot contain itself");
    assert!(!h.state().doc.dirty());
    run(&mut h, Cmd::EditPrefab(RED.into()));
    said(&run(&mut h, add(RED)), "a prefab cannot contain itself");
    assert!(!h.state().doc.dirty());
    // Its base in it is no circle.
    run(&mut h, add(STAND));
    assert_eq!(changes(&h, &[0]), ["cap: tint", "added stand-2"]);
    run(&mut h, Cmd::Undo);
    // Given by an instance to its prefab, neither.
    run(&mut h, Cmd::ExitPrefab);
    let inside = Cmd::Reparent {
        from: LEFT.to_vec(),
        to: Some(part(&RIGHT, &[1])),
    };
    run(&mut h, inside);
    let before = h.state().doc.scene.clone();
    let base = text(STAND);
    let refused = run(&mut h, Cmd::ApplyOverrides(vec![0]));
    said(&refused, "a prefab can not be inside itself");
    assert!(h.state().doc.scene == before);
    assert_eq!(text(STAND), base);
    leave_temp_project(&repo);
}

/// Two entities that are almost the prefab, one with something it has no
/// place for: the report says what each would keep and lose before anything is
/// done, and the command does that, in one step.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn entities_are_replaced_with_a_prefab() {
    let copy = |name: &str, x: f32| {
        let mut e = stand().root;
        e.name = name.into();
        e.transform.pos = [x, 0.0, 1.0];
        e.transform.rot = [0.0, 30.0, 0.0];
        e
    };
    let mut a = copy("a", -2.0);
    a.children[1].transform.pos[1] = 1.75;
    a.tags.push("wood".into());
    let entities = vec![a, copy("b", 2.0), crate_at("free", [0.0; 3])];
    let Some((mut h, _tmp, repo)) = editor(entities, &red()) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let was = [drawn(&h, "cap"), drawn(&h, "flag")];
    run(&mut h, Cmd::SelectMany(vec![vec![0], vec![1]]));
    click(&mut h, "GameObject");
    click(&mut h, "Replace With Prefab…");
    crate::ui_tests::pick(&mut h, "Prefab to put", STAND);
    evidence(&mut h, "overrides-replace.png");
    assert!(h.query_by_label_contains("keeps cap: position").is_some());
    assert!(
        h.query_by_label_contains("a: tags").is_some(),
        "what is lost is said"
    );
    assert!(
        h.query_by_label_contains("1 is what the prefab is already")
            .is_some()
    );
    assert!(h.state().doc.scene == before, "nothing is done yet");
    click(&mut h, "Replace");
    let scene = h.state().doc.scene.clone();
    let of = |i: usize| scene.entities[i].prefab.clone().unwrap();
    assert_eq!(
        (&*of(0).path, changes(&h, &[0])),
        (STAND, vec!["cap: position".to_string()])
    );
    assert_eq!(of(1), PrefabInstance::new(STAND));
    for i in 0..2 {
        let (now, was) = (&scene.entities[i], &before.entities[i]);
        assert_eq!((&now.name, now.transform), (&was.name, was.transform));
    }
    assert_eq!([drawn(&h, "cap"), drawn(&h, "flag")], was);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");

    // Without what is different, from the row's menu, on it alone.
    let at = rows(&h, "a")[0].center();
    run(&mut h, Cmd::Select(None));
    press_at(&mut h, at, egui::PointerButton::Secondary, Modifiers::NONE);
    click(&mut h, "Replace with prefab…");
    crate::ui_tests::pick(&mut h, "Prefab to put", STAND);
    click(&mut h, "Keep what is different");
    assert!(h.query_by_label_contains("loses cap: position").is_some());
    click(&mut h, "Replace");
    assert!(changes(&h, &[0]).is_empty());
    assert!(h.state().doc.scene.entities[1].prefab.is_none());
    undo(&mut h);

    // A part of a prefab is not replaced in an instance, and in a prefab
    // nothing is by what has it inside.
    let mut left = instance("left", STAND, 0.0);
    left.children.clear();
    h.state_mut().doc.scene.entities.push(left);
    h.run_steps(3);
    let paths = vec![part(&[3], &[1])];
    let app = h.state_mut();
    let why = app.replace_report(&paths, RED, true).unwrap_err();
    assert!(why.contains("`cap` is a part of `prefabs/stand`"), "{why}");
    run(&mut h, Cmd::EditPrefab(STAND.into()));
    let app = h.state_mut();
    let why = app.replace_report(&[vec![0, 1]], RED, true).unwrap_err();
    assert!(why.contains("a prefab cannot contain itself"), "{why}");
    let why = app.replace_report(&[vec![0]], RED, true).unwrap_err();
    assert!(why.contains("the prefab root"), "{why}");
    leave_temp_project(&repo);
}

/// What is dropped from Assets on a part's row: a material is what the
/// instance changes, a model is under the part, in the instance alone.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn assets_go_on_a_part() {
    let Some((mut h, tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let file = tmp.path().join("assets/materials/wet.material.ron");
    std::fs::write(file, trino_scene::MaterialDef::default().to_ron()).unwrap();
    for _ in 0..200 {
        if h.state().lib.materials.contains_key("materials/wet") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.run_steps(1);
    }
    let to = |payload| Cmd::AddAssetUnder(payload, part(&LEFT, &[1]));
    run(&mut h, to(AssetPayload::Material("materials/wet".into())));
    assert_eq!(changes(&h, &LEFT), ["cap: material"]);
    assert_eq!(
        overrides(&h, &LEFT)[0].material.as_deref(),
        Some("materials/wet")
    );
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    run(&mut h, to(AssetPayload::Model("models/crate".into())));
    assert_eq!(changes(&h, &LEFT), ["cap: added crate"]);
    assert_eq!(overrides(&h, &LEFT)[0].target, "cap");
    assert_eq!(drawn(&h, "cap/crate"), [[-3.0, 1.5, 0.0]]);
    assert!(overrides(&h, &RIGHT).is_empty());
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step each");
    leave_temp_project(&repo);
}

/// The view through the camera of a part goes on when the part is not
/// selected any more, and one that the instance adds has the same button.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_view_looks_through_a_parts_camera() {
    let mut eye = Entity::new("eye").at([0.0, 1.0, -4.0]);
    eye.camera = Some(trino_scene::CameraComponent::default());
    let mast = Prefab::new(with(
        Entity::new("mast"),
        vec![crate_at("foot", [0.0; 3]), eye],
    ));
    let prefabs = [("prefabs/mast", mast.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(vec![instance("one", "prefabs/mast", 0.0)], &prefabs)
    else {
        return;
    };
    // (A part's camera is one of its instance's.)
    let through = |h: &Window| {
        let through = h.state().scene_view.through();
        through.map(|t| (t.path.clone(), t.name().to_string()))
    };
    let of = |name: &str| Some((LEFT.to_vec(), name.to_string()));
    let look = |h: &mut Window, label: &str| {
        h.get_by_label(label).click_accesskit();
        h.run_steps(4);
    };
    click_row(&mut h, "eye, a part");
    look(&mut h, "Look through this camera");
    assert_eq!(through(&h), of("eye"));
    h.get_by_label_contains("Looking through eye");
    run(&mut h, Cmd::Select(None));
    assert_eq!(through(&h), of("eye"));
    let camera = h.state().scene_view.cam;
    assert!((camera.eye().z + 4.0).abs() < 0.01, "{:?}", camera.eye());

    run(&mut h, Cmd::LookThrough(None));
    let parent = Some(part(&LEFT, &[0]));
    let mut own = crate::panels::hierarchy::new_camera([0.0, 0.5, -6.0]);
    own.name = "own".into();
    let entity = Box::new(own);
    run(&mut h, Cmd::Create { parent, entity });
    assert_eq!(changes(&h, &LEFT), ["foot: added own"]);
    look(&mut h, &format!("{} Look through", crate::theme::icon::EYE));
    assert_eq!(through(&h), of("own"));
    run(&mut h, Cmd::Select(None));
    assert_eq!(through(&h), of("own"));
    leave_temp_project(&repo);
}

/// Parts of two instances selected together: each command is each one's own
/// change and one step for all; and a part copied is an entity like any other.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn several_parts_are_worked_on_at_once() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let both = vec![part(&LEFT, &[1]), part(&RIGHT, &[0])];
    run(&mut h, Cmd::SelectMany(both.clone()));
    assert_eq!(h.state().doc.selection(), both);
    h.key_press(Key::Delete);
    h.run_steps(4);
    assert_eq!(changes(&h, &LEFT), ["cap: removed"]);
    assert_eq!(changes(&h, &RIGHT), ["post: removed"]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");

    run(&mut h, Cmd::SelectMany(both.clone()));
    run(&mut h, Cmd::DuplicateInPlace);
    let added = |h: &Window, at: &[usize]| {
        let all = overrides(h, at);
        all.iter()
            .flat_map(|o| o.added.iter().map(|e| e.name.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!((added(&h, &LEFT).len(), added(&h, &RIGHT).len()), (1, 1));
    assert_eq!(
        drawn(&h, "stand/cap").len() + drawn(&h, "stand/post").len(),
        4
    );
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // Copied from one instance, beside the crate of the scene.
    run(&mut h, Cmd::Select(Some(part(&LEFT, &[1]))));
    let text = crate::ui_tests_hierarchy::copied(&mut h, egui::Event::Copy);
    assert!(h.state().doc.scene == before, "a copy changes nothing");
    run(&mut h, Cmd::Select(Some(vec![2])));
    h.event(egui::Event::Paste(text));
    h.run_steps(4);
    let scene = &h.state().doc.scene;
    assert_eq!(scene.entities.len(), before.entities.len() + 1);
    let pasted = scene.entities.last().unwrap();
    assert_eq!(
        (pasted.name.as_str(), pasted.transform.pos),
        ("cap", [0.0, 1.5, 0.0])
    );
    assert!(pasted.model.is_some() && pasted.prefab.is_none());
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    leave_temp_project(&repo);
}

/// Its prefab's file changes while a part is selected: what is edited next is
/// the part as it is now, not as it was when it was selected.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_selected_part_follows_its_prefab() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "cap, a part");
    let mut there = Prefab::from_ron(&text(STAND)).unwrap();
    there.root.children[1].transform.pos[1] = 1.75;
    // (And it is the third of its brothers now.)
    let new = crate_at("new", [0.0, 0.0, -1.5]);
    there.root.children.insert(0, new);
    std::fs::write(file_of(STAND), there.to_ron()).unwrap();
    let moved = [[-3.0, 1.75, 0.0], [3.0, 1.75, 0.0]];
    for _ in 0..100 {
        if drawn(&h, "stand/cap") == moved {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.run_steps(1);
    }
    h.run_steps(2);
    assert_eq!(drawn(&h, "stand/cap"), moved);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[2])));
    set_value(&mut h, "Position X", 0.5);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    assert_eq!(
        drawn(&h, "stand/cap"),
        [[-2.5, 1.75, 0.0], [3.0, 1.75, 0.0]]
    );
    leave_temp_project(&repo);
}

/// Do `cmd` in the next frame, before a watcher tells of a file written just
/// now. What it tells during that frame waits for the next one: a frame of a
/// slow machine is longer than the 200 ms the watcher holds.
fn at_once(h: &mut Window, cmd: Cmd) -> Vec<String> {
    let from = h.state().log.entries.len();
    h.state_mut().cmds.push(cmd);
    let (_quiet, nothing) = std::sync::mpsc::channel();
    let told = std::mem::replace(&mut h.state_mut().file_events, nothing);
    h.run_steps(1);
    h.state_mut().file_events = told;
    let said = h.state().log.entries.iter().skip(from);
    said.map(|l| l.text.clone()).collect()
}

/// Run frames until `done`, for what another program wrote.
fn until(h: &mut Window, done: impl Fn(&Window) -> bool) {
    for _ in 0..200 {
        if done(h) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.run_steps(1);
    }
    h.run_steps(2);
    assert!(done(h), "it did not come");
}

/// Let the watcher tell of all that was written.
fn settle(h: &mut Window) {
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.run_steps(1);
    }
}

/// The names of the items the views say are the active entity's.
fn outlined(h: &Window) -> Vec<String> {
    let app = h.state();
    let range = app.index.parts()[0].clone();
    let items = &app.resolved.items[range];
    items.iter().map(|i| i.name.clone()).collect()
}

fn errors_saying(h: &Window, what: &str) -> usize {
    let entries = h.state().log.entries.iter();
    let errors = entries.filter(|l| l.level == crate::log::Level::Error);
    errors.filter(|l| l.text.contains(what)).count()
}

/// A prefab's file that does not open is not written over by an apply or a
/// save, before the watcher tells of it too; an undo puts back the text the
/// file had, whether it opens or not, and takes away a file that an apply made
/// again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_file_that_does_not_open_is_not_written_over() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "cap, a part");
    set_value(&mut h, "Position Y", 2.0);
    run(&mut h, Cmd::Select(Some(LEFT.to_vec())));
    let apply = || Cmd::ApplyOverrides(LEFT.to_vec());
    let good = text(STAND);
    let broken = format!("<<<<<<< ours\n{good}");
    std::fs::write(file_of(STAND), &broken).unwrap();
    said(&at_once(&mut h, apply()), "can not be read");
    assert_eq!(text(STAND), broken);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);

    std::fs::remove_file(file_of(STAND)).unwrap();
    said(&at_once(&mut h, apply()), "was gone, and is written again");
    assert!(text(STAND).contains("cap") && changes(&h, &LEFT).is_empty());
    undo(&mut h);
    assert!(!std::path::Path::new(&file_of(STAND)).exists());
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    redo(&mut h);
    assert!(text(STAND).contains("cap") && changes(&h, &LEFT).is_empty());
    undo(&mut h);
    assert!(!std::path::Path::new(&file_of(STAND)).exists());

    // Emptied: there is nothing of anybody's to lose, and it comes back empty.
    std::fs::write(file_of(STAND), &good).unwrap();
    settle(&mut h);
    std::fs::write(file_of(STAND), "").unwrap();
    at_once(&mut h, apply());
    assert!(changes(&h, &LEFT).is_empty());
    assert!(text(STAND).contains("cap"));
    undo(&mut h);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    assert_eq!(text(STAND), "");
    let cap = &h.state().lib.prefabs[STAND].root.children[1];
    assert_eq!(cap.transform.pos[1], 1.5);

    // Open in the editor, no save goes over it until it is corrected.
    std::fs::write(file_of(STAND), &good).unwrap();
    settle(&mut h);
    run(&mut h, Cmd::EditPrefab(STAND.into()));
    run(&mut h, Cmd::Select(Some(vec![0, 1])));
    set_value(&mut h, "Position Y", 2.25);
    std::fs::write(file_of(STAND), &broken).unwrap();
    for _ in 0..2 {
        said(&at_once(&mut h, Cmd::Save), "until it is corrected");
        assert_eq!(text(STAND), broken);
        assert!(h.state().doc.dirty());
    }
    std::fs::write(file_of(STAND), &good).unwrap();
    settle(&mut h);
    run(&mut h, Cmd::Save);
    assert!(text(STAND).contains("2.25") && !h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// A prefab's file is replaced whole, never written in place: what still holds
/// the old one has all of it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_file_is_replaced_whole() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "cap, a part");
    set_value(&mut h, "Position Y", 2.0);
    let old = text(STAND);
    std::fs::hard_link(file_of(STAND), "kept").unwrap();
    run(&mut h, Cmd::ApplyOverrides(LEFT.to_vec()));
    assert!(text(STAND) != old);
    assert_eq!(std::fs::read_to_string("kept").unwrap(), old);
    leave_temp_project(&repo);
}

/// The parts selected in a tab are the ones selected when it is shown again,
/// whatever has the same place in the other.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn each_tab_keeps_its_part() {
    let feet = vec![
        crate_at("foot", [0.0; 3]),
        crate_at("sail", [0.0, 1.5, 0.0]),
    ];
    let mast = Prefab::new(with(Entity::new("mast"), feet));
    let prefabs = [("prefabs/mast", mast.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(scene(), &prefabs) else {
        return;
    };
    let mut other = Scene::new("other");
    other.entities = vec![instance("ship", "prefabs/mast", 0.0)];
    std::fs::write("scenes/other.scene.ron", other.to_ron()).unwrap();
    let selected = |h: &Window| h.state().doc.sel.active().cloned();
    click_row(&mut h, "cap, a part");
    run(&mut h, Cmd::OpenScene("scenes/other.scene.ron".into()));
    h.state_mut().expanded.insert(vec![0]);
    h.run_steps(3);
    click_row(&mut h, "sail, a part");
    assert_eq!(selected(&h), Some(part(&[0], &[1])));
    for name in ["cap", "sail", "cap"] {
        // (The other of the two: the one not shown.)
        run(&mut h, Cmd::SwitchScene(0));
        assert_eq!(selected(&h), Some(part(&[0], &[1])), "{name}");
        assert!(h.query_by_label_contains("A part of ").is_some());
        let at = selected(&h).unwrap();
        assert_eq!(h.state_mut().name_at(&at).as_deref(), Some(name));
    }
    leave_temp_project(&repo);
}

/// An entity an instance adds stays selected when it is renamed, and the rest
/// of the typing is its name's.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_added_entity_is_renamed_and_stays_selected() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let entity = Box::new(crate_at("mine", [0.0, 1.0, 0.0]));
    let parent = Some(part(&LEFT, &[1]));
    run(&mut h, Cmd::Create { parent, entity });
    let mine = part(&LEFT, &[1, 0]);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(mine.clone()));
    let name = |h: &Window| overrides(h, &LEFT)[0].added[0].name.clone();

    // In the Inspector, a letter at a time.
    let role = egui::accesskit::Role::TextInput;
    h.get_by(|n| n.role() == role && n.value().as_deref() == Some("mine"))
        .focus();
    h.run_steps(2);
    h.key_press(Key::End);
    for letter in ["x", "y", "z"] {
        h.event(egui::Event::Text(letter.into()));
        h.run_steps(3);
        assert_eq!(h.state().doc.sel.active().cloned(), Some(mine.clone()));
    }
    assert_eq!(name(&h), "minexyz");
    h.key_press(Key::Enter);
    h.run_steps(3);

    // By its row.
    run(&mut h, Cmd::Rename);
    h.event(egui::Event::Text("yours".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_eq!(name(&h), "yours");
    assert_eq!(h.state().doc.sel.active().cloned(), Some(mine));
    leave_temp_project(&repo);
}

/// Where the Inspector would put a prefab inside itself, it is refused.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_inspector_puts_no_circle_in_a_prefab() {
    let plain = Prefab::new(crate_at("zbox", [0.0; 3])).to_ron();
    // (A variant of the stand that is first of every list.)
    let [(_, text)] = red();
    const FIRST: &str = "prefabs/a-red";
    let prefabs = [(FIRST, text), ("prefabs/zbox", plain)];
    let Some((mut h, _tmp, repo)) = editor(scene(), &prefabs) else {
        return;
    };
    run(&mut h, Cmd::EditPrefab(STAND.into()));
    run(&mut h, Cmd::CreateEmpty(false));
    let at = h.state().doc.sel.active().cloned().unwrap();
    let source = |h: &Window| {
        let e = h.state().doc.scene.get(&at).unwrap();
        e.prefab.as_ref().map(|i| i.path.clone())
    };
    let circle = "a prefab cannot contain itself";
    // (The first of the list would be one.)
    click(&mut h, "Add component");
    click(&mut h, "Prefab instance");
    let added = source(&h);
    assert!(
        added.is_some() && added.as_deref() != Some(FIRST),
        "{added:?}"
    );
    crate::ui_tests::pick(&mut h, "Source", FIRST);
    assert_eq!(source(&h), added);
    assert_eq!(errors_saying(&h, circle), 1);
    // Nor by pasting the values of one.
    let paste = Cmd::PasteValues(crate::multi::clip::Part::Component("prefab".into()));
    run(&mut h, paste);
    let values = format!("Prefab((path: \"{FIRST}\"))");
    h.event(egui::Event::Paste(values));
    h.run_steps(3);
    assert_eq!(source(&h), added);
    assert_eq!(errors_saying(&h, circle), 2);

    // What an instance adds to its prefab is in it too.
    let mut holder = instance("holder", "prefabs/zbox", 0.0);
    holder.prefab.as_mut().unwrap().overrides = vec![Override {
        added: vec![instance("inside", FIRST, 0.0)],
        ..Default::default()
    }];
    let clip = trino_scene::clip::Clip {
        entities: vec![holder],
        from: vec!["holder".into()],
    };
    let before = h.state().doc.scene.clone();
    let refused = run(&mut h, Cmd::PasteEntities(Box::new(clip)));
    said(&refused, circle);
    assert!(h.state().doc.scene == before);
    // And a replacement that is refused leaves the document as it was.
    let replace = Cmd::ReplaceWith {
        paths: vec![vec![0, 1]],
        logical: FIRST.into(),
        keep: true,
    };
    said(&run(&mut h, replace), circle);
    assert!(h.state().doc.scene == before);
    leave_temp_project(&repo);
}

/// The outline goes where the selection goes, between an instance's own child
/// and its parts, which have one path when they are open.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_outline_follows_the_selection_into_the_parts() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    run(&mut h, Cmd::Select(Some(vec![0, 0])));
    assert_eq!(outlined(&h), ["left/pet"]);
    run(&mut h, Cmd::Select(Some(part(&LEFT, &[]))));
    assert!(
        outlined(&h).iter().any(|n| n == "left/stand/cap"),
        "{:?}",
        outlined(&h)
    );
    run(&mut h, Cmd::Select(Some(vec![0, 0])));
    assert_eq!(outlined(&h), ["left/pet"]);
    leave_temp_project(&repo);
}

/// A box takes entities, never parts, with a part selected too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_box_takes_no_part() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "post, a part");
    let cap = proj(&h).project(Vec3::new(-3.0, 1.5, 0.0)).unwrap();
    let from = cap + egui::vec2(-60.0, -60.0);
    drag(&mut h, &[from, cap, cap + egui::vec2(12.0, 12.0)]);
    assert_eq!(h.state().doc.selection(), [LEFT.to_vec()]);
    leave_temp_project(&repo);
}

/// The dialog of Replace with prefab goes when the document changes under it:
/// its paths may be other entities.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_replacement_asked_for_is_not_done_to_another_entity() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let dialog = crate::dialogs::Dialog::replace_with(vec![vec![2]]);
    run(&mut h, Cmd::Open(dialog));
    crate::ui_tests::pick(&mut h, "Prefab to put", STAND);
    assert!(h.state().dialog.is_some());
    let mut theirs = h.state().doc.scene.clone();
    theirs
        .entities
        .insert(2, crate_at("before", [0.0, 0.0, 2.0]));
    std::fs::write("scenes/showcase.scene.ron", theirs.to_ron()).unwrap();
    until(&mut h, |h| h.state().doc.scene.entities.len() == 4);
    assert!(h.state().dialog.is_none());
    assert!(h.state().doc.scene.entities[2].prefab.is_none());
    assert!(!h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// Of two parts of a name, what an instance says by it is the first one's.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_second_part_of_a_name_is_not_marked_as_the_first() {
    let arms = vec![crate_at("arm", [0.0; 3]), crate_at("arm", [1.5, 0.0, 0.0])];
    let twins = Prefab::new(with(Entity::new("twins"), arms));
    let mut one = instance("one", "prefabs/twins", 0.0);
    one.prefab.as_mut().unwrap().overrides = vec![Override {
        target: "arm".into(),
        tint: Some([255, 0, 0, 255]),
        ..Default::default()
    }];
    let prefabs = [("prefabs/twins", twins.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(vec![one], &prefabs) else {
        return;
    };
    assert_eq!(rows(&h, "arm, a part changed here").len(), 1);
    assert_eq!(rows(&h, "arm, a part").len(), 1);
    click_row(&mut h, "arm, a part changed here");
    assert!(h.query_by_label("Revert tint of arm").is_some());
    click_row(&mut h, "arm, a part");
    assert!(h.query_by_label_contains("A part of one").is_some());
    assert!(h.query_by_label("Revert tint of arm").is_none());
    leave_temp_project(&repo);
}

/// A part and its whole instance selected: the Inspector shows the part, and
/// what is done to the selection is done to the instance.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_and_its_instance_are_selected_together() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    click_row(&mut h, "left");
    let cap = rows(&h, "cap, a part")[0].center();
    press_at(
        &mut h,
        cap,
        egui::PointerButton::Primary,
        Modifiers::COMMAND,
    );
    let both = [part(&LEFT, &[1]), LEFT.to_vec()];
    assert_eq!(h.state().doc.selection(), both);
    assert!(h.query_by_label_contains("A part of left").is_some());
    h.key_press(Key::Delete);
    h.run_steps(4);
    assert_eq!(h.state().doc.scene.entities.len(), 2);
    assert_eq!(h.state().doc.scene.entities[0].name, "right");
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    leave_temp_project(&repo);
}

/// What was edited before an apply is a step of its own, and Revert all is of
/// each instance it is asked of.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_undo_of_an_apply_takes_nothing_else() {
    let mut entities = scene();
    for e in &mut entities[..2] {
        let says = e.prefab.as_mut().unwrap();
        says.overrides = vec![Override {
            target: "cap".into(),
            visible: Some(false),
            ..Default::default()
        }];
    }
    let Some((mut h, _tmp, repo)) = editor(entities, &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let both = vec![LEFT.to_vec(), RIGHT.to_vec()];
    run(&mut h, Cmd::RevertOverrides(both));
    assert!(overrides(&h, &LEFT).is_empty() && overrides(&h, &RIGHT).is_empty());
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");

    // Edited, and applied in the same frame.
    h.state_mut().doc.scene.entities[2].tags = vec!["edited".into()];
    run(&mut h, Cmd::ApplyOverrides(LEFT.to_vec()));
    assert!(overrides(&h, &LEFT).is_empty());
    undo(&mut h);
    assert_eq!(overrides(&h, &LEFT).len(), 1);
    assert_eq!(h.state().doc.scene.entities[2].tags, ["edited"]);
    leave_temp_project(&repo);
}

/// An undo that can not write the prefab's file back says so, and the library
/// goes on with what the file has.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_undo_that_can_not_write_says_so() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "cap, a part");
    set_value(&mut h, "Position Y", 2.0);
    run(&mut h, Cmd::ApplyOverrides(LEFT.to_vec()));
    let new = text(STAND);
    let kept = |on: bool| {
        let file = file_of(STAND);
        let mut may = std::fs::metadata(&file).unwrap().permissions();
        may.set_readonly(on);
        std::fs::set_permissions(&file, may).unwrap();
    };
    kept(true);
    let said_so = run(&mut h, Cmd::Undo);
    said(
        &said_so,
        "stays as it is, only the scene changed: cannot write",
    );
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    assert_eq!(text(STAND), new);
    let cap = &h.state().lib.prefabs[STAND].root.children[1];
    assert_eq!(cap.transform.pos[1], 2.0);
    kept(false);
    leave_temp_project(&repo);
}

/// A variant whose file can not be written leaves the instance as it was.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_variant_that_can_not_be_written_changes_nothing() {
    let mut entities = scene();
    let says = entities[0].prefab.as_mut().unwrap();
    says.overrides = vec![Override {
        target: "cap".into(),
        visible: Some(false),
        ..Default::default()
    }];
    let Some((mut h, _tmp, repo)) = editor(entities, &[]) else {
        return;
    };
    let kept = |on: bool| {
        let mut may = std::fs::metadata("prefabs/locked").unwrap().permissions();
        may.set_readonly(on);
        std::fs::set_permissions("prefabs/locked", may).unwrap();
    };
    std::fs::create_dir_all("prefabs/locked").unwrap();
    kept(true);
    let before = h.state().doc.scene.clone();
    let of = crate::app::VariantOf::Instance(LEFT.to_vec());
    let refused = run(&mut h, Cmd::MakeVariant(of, "locked/x".into()));
    said(&refused, "cannot write");
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo());
    assert!(!h.state().lib.prefabs.contains_key("prefabs/locked/x"));
    kept(false);
    leave_temp_project(&repo);
}

/// A refusal that goes on, frame after frame, is said once.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_refused_edit_is_said_once() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "cap, a part");
    for frame in 1..10 {
        h.state_mut().with_parts(frame, false, |app| {
            let at = app.doc.sel.active().cloned().unwrap();
            app.doc.scene.get_mut(&at).unwrap().name = "lid".into();
        });
    }
    assert_eq!(errors_saying(&h, "cap"), 1);
    assert!(overrides(&h, &LEFT).is_empty());
    leave_temp_project(&repo);
}

/// A part of a part is put back from its row, and a part that is gone from its
/// prefab leaves its instance selected.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_that_goes_and_one_that_comes_back() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    run(&mut h, Cmd::Delete(part(&LEFT, &[0, 0])));
    assert_eq!(changes(&h, &LEFT), ["post/flag: removed"]);
    click(&mut h, "Put flag back");
    assert!(h.state().doc.scene == before);

    // With several instances selected a click takes an instance, no part.
    run(&mut h, Cmd::SelectMany(vec![LEFT.to_vec(), RIGHT.to_vec()]));
    let cap = proj(&h).project(Vec3::new(-2.7, 2.2, 0.0)).unwrap();
    click_at(&mut h, cap);
    assert_eq!(h.state().doc.selection(), [LEFT.to_vec()]);

    click_row(&mut h, "cap, a part");
    let mut there = Prefab::from_ron(&text(STAND)).unwrap();
    there.root.children.remove(1);
    std::fs::write(file_of(STAND), there.to_ron()).unwrap();
    until(&mut h, |h| drawn(h, "stand/cap").is_empty());
    assert_eq!(h.state().doc.selection(), [LEFT.to_vec()]);
    leave_temp_project(&repo);
}

/// Parts dragged or moved to where their instance, or what holds it, is the
/// destination go out of the instance into it: the destination holds nothing
/// that moves.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_is_moved_into_its_instance_or_what_holds_it() {
    let left = with(
        instance("left", STAND, -3.0),
        vec![crate_at("pet", [-1.5, 0.0, 0.0])],
    );
    let group = with(Entity::new("group"), vec![instance("right", STAND, 3.0)]);
    let Some((mut h, _tmp, repo)) = editor(vec![left, group], &[]) else {
        return;
    };
    h.state_mut().expanded.insert(vec![1, 0]);
    let entity = Box::new(crate_at("x", [0.0, 1.0, 0.0]));
    let parent = Some(part(&LEFT, &[1]));
    run(&mut h, Cmd::Create { parent, entity });
    let before = h.state().doc.scene.clone();
    let names = |h: &Window, at: &[usize]| {
        let e = h.state().doc.scene.get(at).unwrap();
        e.children
            .iter()
            .map(|c| c.name.clone())
            .collect::<Vec<_>>()
    };
    let drop_on = |h: &mut Window, row: Rect, on: &str| {
        let on = rows(h, on)[0].center();
        let from = row.center();
        drag(h, &[from, from.lerp(on, 0.5), on]);
        h.run_steps(3);
    };

    // What the instance added, onto the instance's own row.
    click_row(&mut h, "x, added here");
    let row = rows(&h, "x, added here")[0];
    drop_on(&mut h, row, "left");
    assert_eq!(names(&h, &LEFT), ["pet", "x"]);
    assert!(changes(&h, &LEFT).is_empty());
    assert_eq!(h.state().doc.selection(), [vec![0, 1]]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // A part of the prefab, onto the group that holds its instance: it is out
    // of the instance, as one deleted is, and an entity where it was put.
    let row = *rows(&h, "cap, a part").last().unwrap();
    click_at(&mut h, row.center());
    assert_eq!(
        h.state().doc.sel.active().cloned(),
        Some(part(&[1, 0], &[1]))
    );
    drop_on(&mut h, row, "group");
    assert_eq!(names(&h, &[1]), ["right", "cap"]);
    assert_eq!(changes(&h, &[1, 0]), ["cap: removed"]);
    assert_eq!(h.state().doc.selection(), [vec![1, 1]]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // At a place among the instance's own children: the number is that of the
    // closed scene.
    for (at, then) in [(0, ["cap", "pet"]), (1, ["pet", "cap"])] {
        run(&mut h, Cmd::Select(Some(part(&LEFT, &[1]))));
        let paths = vec![part(&LEFT, &[1])];
        let to = Some(LEFT.to_vec());
        run(&mut h, Cmd::Move { paths, to, at });
        assert_eq!(names(&h, &LEFT), then, "at {at}");
        undo(&mut h);
        assert!(h.state().doc.scene == before);
    }

    // To the root, before the instance, which is the first of it.
    run(&mut h, Cmd::Select(Some(part(&LEFT, &[1]))));
    let paths = vec![part(&LEFT, &[1])];
    run(
        &mut h,
        Cmd::Move {
            paths,
            to: None,
            at: 0,
        },
    );
    let first = |h: &Window| h.state().doc.scene.entities[0].name.clone();
    assert_eq!(first(&h), "cap");
    assert_eq!(changes(&h, &[1]), ["cap: removed"]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // By the row's Move to root, and under the root of the instance's parts.
    let (from, to) = (part(&LEFT, &[1]), Some(LEFT.to_vec()));
    run(&mut h, Cmd::Reparent { from, to });
    assert_eq!(names(&h, &LEFT), ["pet", "cap"]);
    undo(&mut h);
    let paths = vec![part(&LEFT, &[0, 0])];
    let (to, at) = (Some(part(&LEFT, &[])), usize::MAX);
    run(&mut h, Cmd::Move { paths, to, at });
    let done = changes(&h, &LEFT);
    assert!(done.contains(&"post/flag: removed".to_string()), "{done:?}");
    let done = overrides(&h, &LEFT);
    let under_root = done.iter().find(|o| o.target.is_empty()).unwrap();
    assert_eq!(under_root.added[0].name, "flag");
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // What is not there is not moved, and that is said.
    let gone = vec![9];
    h.state_mut().doc.select_only(Some(gone.clone()));
    let paths = vec![gone];
    let refused = run(
        &mut h,
        Cmd::Move {
            paths,
            to: None,
            at: 0,
        },
    );
    said(&refused, "nothing to move");
    assert!(h.state().doc.scene == before);
    leave_temp_project(&repo);
}

/// An undo selects what its step had selected, whatever has the names that were
/// at those places just before.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_undo_selects_the_part_of_its_step() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let selected = |h: &Window| h.state().doc.sel.active().cloned();
    // `cap` takes the place of `post`, which is deleted.
    click_row(&mut h, "post, a part");
    h.key_press(Key::Delete);
    h.run_steps(4);
    click_row(&mut h, "cap, a part");
    assert_eq!(selected(&h), Some(part(&LEFT, &[0])));
    undo(&mut h);
    assert_eq!(selected(&h), Some(part(&LEFT, &[0])));
    let at = selected(&h).unwrap();
    assert_eq!(h.state_mut().name_at(&at).as_deref(), Some("post"));

    // A rename undone.
    let entity = Box::new(crate_at("mine", [0.0, 1.0, 0.0]));
    let parent = Some(part(&LEFT, &[1]));
    run(&mut h, Cmd::Create { parent, entity });
    let mine = part(&LEFT, &[1, 0]);
    run(&mut h, Cmd::Rename);
    h.event(egui::Event::Text("yours".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state_mut().name_at(&mine).as_deref(), Some("yours"));
    undo(&mut h);
    assert_eq!(h.state_mut().name_at(&mine).as_deref(), Some("mine"));
    assert_eq!(selected(&h), Some(mine.clone()));
    redo(&mut h);
    assert_eq!(selected(&h), Some(mine));
    leave_temp_project(&repo);
}

/// The project's command after a save is told of a variant made, and of the
/// prefab an undo or a redo of an apply writes back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn what_writes_a_prefab_tells_the_command_after_a_save() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    // (Never allowed: what it would be told stays.)
    let config = "[project]\nname = \"kart\"\n[editor]\nafter_save = [\"never-allowed\"]\n";
    std::fs::write("trino.toml", config).unwrap();
    let told = |h: &mut Window| h.state_mut().after_save.take_waiting();
    told(&mut h);
    let of = crate::app::VariantOf::Prefab(STAND.into());
    run(&mut h, Cmd::MakeVariant(of, "tall".into()));
    assert_eq!(told(&mut h), ["prefabs/tall.prefab.ron"]);
    click_row(&mut h, "cap, a part");
    set_value(&mut h, "Position Y", 2.0);
    let of = crate::app::VariantOf::Instance(LEFT.to_vec());
    run(&mut h, Cmd::MakeVariant(of, "high".into()));
    assert_eq!(told(&mut h), ["prefabs/high.prefab.ron"]);
    undo(&mut h);

    run(&mut h, Cmd::ApplyOverrides(LEFT.to_vec()));
    assert_eq!(told(&mut h), [file_of(STAND)]);
    undo(&mut h);
    assert_eq!(told(&mut h), [file_of(STAND)]);
    redo(&mut h);
    assert_eq!(told(&mut h), [file_of(STAND)]);

    // A file the apply made again goes with its undo: there is none to tell
    // of.
    undo(&mut h);
    told(&mut h);
    std::fs::remove_file(file_of(STAND)).unwrap();
    run(&mut h, Cmd::ApplyOverrides(LEFT.to_vec()));
    assert_eq!(told(&mut h), [file_of(STAND)]);
    undo(&mut h);
    assert!(!std::path::Path::new(&file_of(STAND)).exists());
    assert_eq!(told(&mut h), [""; 0]);
    redo(&mut h);
    assert_eq!(told(&mut h), [file_of(STAND)]);
    leave_temp_project(&repo);
}

/// The dialogs of Create prefab, Create variant and New material for an entity
/// go, as that of Replace does, when the document changes under them.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_asked_for_is_not_made_of_another_entity() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    // A name that is taken keeps the dialog, with why.
    let of = crate::app::VariantOf::Instance(RIGHT.to_vec());
    let mut taken = crate::dialogs::Dialog::make_variant(of.clone(), STAND);
    if let crate::dialogs::Dialog::MakeVariant { name, .. } = &mut taken {
        *name = "stand".into();
    }
    run(&mut h, Cmd::Open(taken));
    click(&mut h, "Create");
    h.run_steps(3);
    assert!(h.state().dialog.is_some() && h.state().dialog_error.is_some());

    let dialogs = [
        crate::dialogs::Dialog::make_variant(of, STAND),
        crate::dialogs::Dialog::make_prefab(vec![2], "free"),
        crate::dialogs::Dialog::new_material_for(vec![2]),
    ];
    for (entities, dialog) in (4..).zip(dialogs) {
        run(&mut h, Cmd::Open(dialog));
        assert!(h.state().dialog.is_some());
        let mut theirs = h.state().doc.scene.clone();
        let new = crate_at("before", [0.0, 0.0, 2.0]);
        theirs.entities.insert(1, new);
        std::fs::write("scenes/showcase.scene.ron", theirs.to_ron()).unwrap();
        until(&mut h, |h| h.state().doc.scene.entities.len() == entities);
        assert!(h.state().dialog.is_none());
        assert!(!h.state().doc.dirty());
    }
    assert!(!std::path::Path::new("prefabs/stand-variant.prefab.ron").exists());
    assert!(!std::path::Path::new("prefabs/free.prefab.ron").exists());
    leave_temp_project(&repo);
}

/// With a part the active one and its whole instance selected too, what is of
/// the active one is done to the part.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_active_part_is_worked_on_with_its_instance_selected() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    run(&mut h, Cmd::Select(Some(vec![2])));
    let text = crate::ui_tests_hierarchy::copied(&mut h, egui::Event::Copy);
    let cap = part(&LEFT, &[1]);
    let both = |h: &mut Window| {
        h.state_mut()
            .doc
            .select_many(vec![part(&LEFT, &[1]), LEFT.to_vec()]);
        h.run_steps(2);
        assert_eq!(h.state().doc.sel.active().cloned(), Some(part(&LEFT, &[1])));
    };
    let back = |h: &mut Window| {
        undo(h);
        assert!(h.state().doc.scene == before);
    };

    both(&mut h);
    h.event(egui::Event::Paste(text));
    h.run_steps(4);
    assert_eq!(changes(&h, &LEFT), ["added free-2"]);
    back(&mut h);

    both(&mut h);
    run(&mut h, Cmd::AlignViewToSelected);
    // (The view looks from where the part is.)
    let eye = h.state().scene_view.cam.settled().eye();
    let off = eye - Vec3::new(-3.0, 1.5, 0.0);
    assert!(off.x.abs() + off.y.abs() + off.z.abs() < 0.01, "{eye:?}");

    both(&mut h);
    let step = [0.0, 1.0, 0.0];
    run(&mut h, Cmd::ArrayCopies { count: 2, step });
    assert_eq!(drawn(&h, "stand/cap").len(), 2);
    assert_eq!(overrides(&h, &LEFT)[0].added.len(), 2);
    back(&mut h);

    h.state_mut().scene_view.cam = crate::gizmo::OrbitCam::default();
    both(&mut h);
    run(&mut h, Cmd::AlignWithView);
    let done = changes(&h, &LEFT);
    assert!(done.contains(&"cap: position".to_string()), "{done:?}");
    assert!(overrides(&h, &RIGHT).is_empty());
    back(&mut h);

    both(&mut h);
    run(&mut h, Cmd::CreateEmpty(true));
    assert_eq!(changes(&h, &LEFT), ["cap: added empty"]);
    back(&mut h);

    // Move To View takes the instance, so that the part lands on the pivot.
    both(&mut h);
    run(&mut h, Cmd::MoveToView);
    let target = h.state().scene_view.cam.target;
    let at = drawn(&h, "stand/cap")[0];
    let off = Vec3::new(at[0], at[1], at[2]) - target;
    assert!(off.x.abs() + off.y.abs() + off.z.abs() < 0.01, "{at:?}");
    assert!(overrides(&h, &LEFT).is_empty());
    assert_eq!(h.state().doc.selection(), [cap, LEFT.to_vec()]);
    back(&mut h);
    leave_temp_project(&repo);
}

/// Align With View tells the camera looked through from the parts that have its
/// path while their instance is open.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_is_aligned_with_a_view_through_its_instances_camera() {
    let mut own = crate::panels::hierarchy::new_camera([0.0, 0.5, -6.0]);
    own.name = "own".into();
    let left = with(instance("left", STAND, -3.0), vec![own]);
    let Some((mut h, _tmp, repo)) = editor(vec![left], &[]) else {
        return;
    };
    run(&mut h, Cmd::LookThrough(Some((vec![0, 0], 0))));
    run(&mut h, Cmd::Select(Some(vec![0, 0])));
    said(&run(&mut h, Cmd::AlignWithView), "through own already");
    run(&mut h, Cmd::Select(Some(part(&LEFT, &[]))));
    let lines = run(&mut h, Cmd::AlignWithView);
    assert!(!lines.iter().any(|l| l.contains("already")), "{lines:?}");
    let done = changes(&h, &LEFT);
    assert!(done.contains(&"position".to_string()), "{done:?}");
    leave_temp_project(&repo);
}

/// Leaving a prefab whose file another program broke does not write over it,
/// however often it is asked.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn leaving_a_prefab_whose_file_broke_writes_nothing() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    run(&mut h, Cmd::EditPrefab(STAND.into()));
    run(&mut h, Cmd::Select(Some(vec![0, 1])));
    set_value(&mut h, "Position Y", 2.25);
    let broken = format!("<<<<<<< ours\n{}", text(STAND));
    std::fs::write(file_of(STAND), &broken).unwrap();
    said(&at_once(&mut h, Cmd::ExitPrefab), "until it is corrected");
    assert_eq!(text(STAND), broken);
    settle(&mut h);
    run(&mut h, Cmd::ExitPrefab);
    assert_eq!(text(STAND), broken);
    assert!(h.state().doc.is_prefab() && h.state().doc.dirty());
    leave_temp_project(&repo);
}

/// The values of a component copied from an entity are pasted on a part.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn values_are_pasted_on_a_part() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let transform = || crate::multi::clip::Part::Component("transform".into());
    run(&mut h, Cmd::Select(Some(vec![2])));
    h.state_mut().cmds.push(Cmd::CopyValues(transform()));
    let text = (0..6).find_map(|_| {
        h.step();
        let said = h.output().platform_output.commands.iter();
        said.filter_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
        .next()
    });
    let text = text.expect("nothing on the clipboard");
    run(&mut h, Cmd::Select(Some(part(&LEFT, &[1]))));
    run(&mut h, Cmd::PasteValues(transform()));
    h.event(egui::Event::Paste(text));
    h.run_steps(4);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    assert_eq!(drawn(&h, "stand/cap")[0], [-3.0, 0.0, -2.0]);
    leave_temp_project(&repo);
}

/// Of the two cameras of an instance's parts, the one looked through is that of
/// the part asked.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_view_looks_through_the_second_camera_of_an_instance() {
    let camera = |name: &str, z: f32| {
        let mut e = Entity::new(name).at([0.0, 1.0, z]);
        e.camera = Some(trino_scene::CameraComponent::default());
        e
    };
    let cameras = vec![camera("eye", -4.0), camera("peep", -6.0)];
    let mast = Prefab::new(with(Entity::new("mast"), cameras));
    let prefabs = [("prefabs/mast", mast.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(vec![instance("one", "prefabs/mast", 0.0)], &prefabs)
    else {
        return;
    };
    click_row(&mut h, "peep, a part");
    h.get_by_label("Look through this camera").click_accesskit();
    h.run_steps(4);
    let through = h.state().scene_view.through().unwrap();
    assert_eq!(through.name(), "peep");
    let eye = h.state().scene_view.cam.eye();
    assert!((eye.z + 6.0).abs() < 0.01, "{eye:?}");
    leave_temp_project(&repo);
}

/// A variant just opened, with nothing selected, takes what is pasted and what
/// is created.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_variant_just_opened_takes_a_paste() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &red()) else {
        return;
    };
    run(&mut h, Cmd::Select(Some(vec![2])));
    let text = crate::ui_tests_hierarchy::copied(&mut h, egui::Event::Copy);
    run(&mut h, Cmd::EditPrefab(RED.into()));
    run(&mut h, Cmd::Select(None));
    h.event(egui::Event::Paste(text));
    h.run_steps(4);
    assert_eq!(changes(&h, &[0]), ["cap: tint", "added free"]);
    run(&mut h, Cmd::Select(None));
    run(&mut h, Cmd::CreateEmpty(false));
    let done = changes(&h, &[0]);
    assert!(done.contains(&"added empty".to_string()), "{done:?}");
    leave_temp_project(&repo);
}

/// An apply whose file can not be written leaves the library with the prefab
/// there was.
#[cfg(unix)]
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_apply_that_fails_leaves_the_library() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let cap = |h: &Window| h.state().lib.prefabs[STAND].root.children[1].transform.pos[1];
    let kept = |on: bool| {
        let mut may = std::fs::metadata(file_of(STAND)).unwrap().permissions();
        may.set_readonly(on);
        std::fs::set_permissions(file_of(STAND), may).unwrap();
    };
    click_row(&mut h, "cap, a part");
    set_value(&mut h, "Position Y", 2.0);
    kept(true);
    said(
        &run(&mut h, Cmd::ApplyOverrides(LEFT.to_vec())),
        "cannot write",
    );
    kept(false);
    assert_eq!(cap(&h), 1.5);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    leave_temp_project(&repo);
}

/// A variant saved is a variant in the library still.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_saved_variant_stays_one_in_the_library() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &red()) else {
        return;
    };
    run(&mut h, Cmd::EditPrefab(RED.into()));
    run(&mut h, Cmd::Select(Some(part(&[0], &[1]))));
    set_value(&mut h, "Position Y", 3.0);
    run(&mut h, Cmd::Save);
    assert!(!h.state().doc.dirty());
    let base = h.state().lib.prefabs[RED].base.as_ref();
    assert_eq!(base.map(|b| b.path.as_str()), Some(STAND));
    leave_temp_project(&repo);
}

/// What the dialog of Replace says would come of it is worked out again when a
/// prefab changes.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_replacement_report_follows_the_prefab() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let dialog = crate::dialogs::Dialog::replace_with(vec![vec![2]]);
    run(&mut h, Cmd::Open(dialog));
    crate::ui_tests::pick(&mut h, "Prefab to put", STAND);
    let report = |h: &Window| match &h.state().dialog {
        Some(crate::dialogs::Dialog::ReplaceWith {
            report: Some((_, all)),
            ..
        }) => format!("{all:?}"),
        _ => String::new(),
    };
    let was = report(&h);
    assert!(!was.is_empty());
    // (The root takes the model the entity has: one difference less.)
    let mut there = Prefab::from_ron(&text(STAND)).unwrap();
    there.root.model = crate_at("free", [0.0; 3]).model;
    std::fs::write(file_of(STAND), there.to_ron()).unwrap();
    until(&mut h, |h| report(h) != was);
    leave_temp_project(&repo);
}

/// Replace With Prefab of an instance selected together with something in it
/// replaces the instance, and what it added stays in it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_replacement_takes_an_instance_with_what_is_selected_in_it() {
    let mut entities = scene();
    let says = entities[0].prefab.as_mut().unwrap();
    says.overrides = vec![Override {
        target: "cap".into(),
        added: vec![crate_at("x", [0.0, 1.0, 0.0])],
        ..Default::default()
    }];
    let Some((mut h, _tmp, repo)) = editor(entities, &red()) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let (cap, x) = (part(&LEFT, &[1]), part(&LEFT, &[1, 0]));
    let kept = ["cap: model", "cap: added x"];
    for both in [
        vec![LEFT.to_vec(), x.clone()],
        vec![x, LEFT.to_vec()],
        vec![cap, LEFT.to_vec()],
    ] {
        h.state_mut().doc.select_many(both);
        h.run_steps(2);
        let paths = h.state().doc.selection();
        let dialog = crate::dialogs::Dialog::replace_with(paths);
        run(&mut h, Cmd::Open(dialog));
        crate::ui_tests::pick(&mut h, "Prefab to put", RED);
        let report = match &h.state().dialog {
            Some(crate::dialogs::Dialog::ReplaceWith {
                report: Some((_, Ok(all))),
                ..
            }) => {
                let all = all.iter().flat_map(|r| &r.changes);
                all.map(|c| c.to_string()).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        assert_eq!(report, kept);
        click(&mut h, "Replace");
        h.run_steps(3);
        assert_eq!(errors_saying(&h, "the instance is gone"), 0);
        assert_eq!(source(&h, &LEFT), RED);
        assert_eq!(changes(&h, &LEFT), kept);
        undo(&mut h);
        assert!(h.state().doc.scene == before);
    }
    leave_temp_project(&repo);
}

/// A dialog whose command failed stays, with why, also when the command left
/// the document changed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_dialog_whose_command_failed_stays_for_another_try() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    // (A file where a folder is to be: nothing can be written under it.)
    std::fs::write("prefabs/locked", "").unwrap();
    let mut dialog = crate::dialogs::Dialog::make_prefab(vec![2], "free");
    if let crate::dialogs::Dialog::MakePrefab { name, .. } = &mut dialog {
        *name = "locked/x".into();
    }
    run(&mut h, Cmd::Open(dialog));
    for _ in 0..2 {
        click(&mut h, "Create");
        h.run_steps(3);
        assert!(h.state().dialog.is_some() && h.state().dialog_error.is_some());
    }
    leave_temp_project(&repo);
}

/// Move To View with a part of an instance selected beside the active entity:
/// the part goes with it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_selected_with_the_active_entity_moves_to_the_view() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    let both = vec![vec![2], part(&RIGHT, &[1])];
    h.state_mut().doc.select_many(both);
    h.run_steps(2);
    run(&mut h, Cmd::MoveToView);
    let target = h.state().scene_view.cam.target;
    let free = h.state().doc.scene.entities[2].transform.pos;
    assert_eq!(free, [target.x, target.y, target.z]);
    assert_eq!(changes(&h, &RIGHT), ["cap: position"]);
    // As far from the entity as it was.
    let cap = drawn(&h, "stand/cap")[1];
    let off = [cap[0] - free[0], cap[1] - free[1], cap[2] - free[2]];
    let was = [3.0, 1.5, 2.0];
    assert!((0..3).all(|i| (off[i] - was[i]).abs() < 0.01), "{off:?}");
    leave_temp_project(&repo);
}

/// What a command selects while an instance is open stays selected when it is
/// closed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_selection_made_with_the_instance_open_stays() {
    let Some((mut h, _tmp, repo)) = editor(scene(), &[]) else {
        return;
    };
    click_row(&mut h, "post, a part");
    run(&mut h, Cmd::SelectChildren);
    assert_eq!(h.state().doc.selection(), [part(&LEFT, &[0, 0])]);
    leave_temp_project(&repo);
}
