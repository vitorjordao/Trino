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

use crate::app::{App, Cmd};
use crate::parts::PARTS;
use crate::tools::gizmo::Gizmo;
use crate::ui_tests::{click, evidence, leave_temp_project, set_value, temp_project_app_with};
use crate::ui_tests_tools::{WIDE, crate_at, drag, proj};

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

#[allow(dead_code)]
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
    assert_eq!(h.state().doc.selected, Some(part(&LEFT, &[1])));
    assert!(h.query_by_label_contains("A part of left").is_some());

    set_value(&mut h, "Position Y", 2.25);
    assert_eq!(changes(&h, &LEFT), ["cap: position"]);
    assert!(overrides(&h, &RIGHT).is_empty());
    assert_eq!(drawn(&h, "stand/cap"), [[-3.0, 2.25, 0.0], [3.0, 1.5, 0.0]]);
    assert_eq!(h.state().doc.selected, Some(part(&LEFT, &[1])));
    assert_eq!(rows(&h, "cap, a part changed here").len(), 1);
    evidence(&mut h, "overrides-part.png");
    let after = h.state().doc.scene.clone();
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    assert_eq!(h.state().doc.selected, Some(part(&LEFT, &[1])));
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
    assert_eq!(h.state().doc.selected, Some(LEFT.to_vec()));
    click_at(&mut h, cap);
    assert_eq!(h.state().doc.selected, Some(part(&LEFT, &[1])));
    // Another part of it, and of the other instance: first the instance.
    let post = on(&h, -3.0, 0.3);
    click_at(&mut h, post);
    assert_eq!(h.state().doc.selected, Some(part(&LEFT, &[0])));
    let other = on(&h, 3.0, 2.2);
    click_at(&mut h, other);
    assert_eq!(h.state().doc.selected, Some(RIGHT.to_vec()));
    // With Ctrl it is the instance that joins or leaves.
    press_at(
        &mut h,
        other,
        egui::PointerButton::Primary,
        Modifiers::COMMAND,
    );
    assert_eq!(h.state().doc.selected, None);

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
    assert_eq!(h.state().doc.selected, Some(LEFT.to_vec()));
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
    let last = &h.state().log.entries.back().unwrap().text;
    assert!(last.contains("stays as it is"), "{last}");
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
