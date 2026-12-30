//! Renaming and moving in the editor, the references following (issue #357,
//! ADR 0112): the Hierarchy, the Inspector's name, a drag, another file. What
//! follows and what does not has its tests in `trino-scene`
//! (`tests/follow.rs`).
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use std::path::Path;

use eframe::egui::{self, Key, Modifiers, Pos2, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_asset_pipeline::scene_check::Checker;
use trino_scene::clip::Refs;
use trino_scene::{Entity, Library, Override, Prefab, PrefabInstance};
use trino_scene::{PropField, PropValue, PropsComponent, Scene};

use crate::app::{App, Cmd, Leave};
use crate::large_scene::settle;
use crate::parts::PARTS;
use crate::ui_tests::{click, leave_temp_project, temp_project_app_timed};

type Window = (Harness<'static, App>, tempfile::TempDir, std::path::PathBuf);

const FILE: &str = "scenes/yard.scene.ron";

/// The editor on `scene`, with other files of the project written first.
fn editor(scene: &Scene, files: &[(&str, String)]) -> Option<Window> {
    let size = egui::vec2(1600.0, 1000.0);
    let mut opened = temp_project_app_timed(size, 1.0 / 60.0, |_, to| {
        for (file, text) in files {
            std::fs::write(to.join(file), text).unwrap();
        }
        std::fs::write(to.join(FILE), scene.to_ron()).unwrap();
    })?;
    open(&mut opened.0, FILE);
    Some(opened)
}

fn open(h: &mut Harness<'static, App>, file: &str) {
    h.state_mut().cmds.push(Cmd::OpenScene(file.into()));
    h.run_steps(3);
    assert_eq!(h.state().doc.path, Path::new(file));
    settle(h);
}

fn with(name: &str, children: Vec<Entity>) -> Entity {
    let mut e = Entity::new(name);
    e.children = children;
    e
}

fn naming(name: &str, to: &[&str]) -> Entity {
    let mut e = Entity::new(name);
    let mut p = PropsComponent::new("lever");
    let all = to.iter().map(|t| t.to_string()).collect();
    p.fields = vec![PropField::new("opens", PropValue::Entities(all))];
    e.set_blocks(vec![p]);
    e
}

/// `yard(gate(hinge), lever)`, `guard`: the lever names the gate, its hinge
/// and the guard.
fn yard() -> Scene {
    let lever = naming("lever", &["yard/gate", "yard/gate/hinge", "guard"]);
    let gate = with("gate", vec![Entity::new("hinge")]);
    let mut s = Scene::new("yard");
    s.entities = vec![with("yard", vec![gate, lever]), Entity::new("guard")];
    s
}

/// The references of the entity called `name`.
fn refs(h: &Harness<'static, App>, name: &str) -> Vec<String> {
    let scene = &h.state().doc.scene;
    let e = scene.get(&crate::ui_tests::find(scene, name)).unwrap();
    let fields = e.blocks().flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

fn row(h: &Harness<'static, App>, name: &str) -> Rect {
    let part = format!("{name}, a part");
    let all = h
        .query_all_by_label(name)
        .chain(h.query_all_by_label(&part));
    let mut all = all.map(|n| n.rect());
    all.find(|r| r.max.x < 420.0 && r.min.y > 100.0 && r.height() > 20.0)
        .unwrap_or_else(|| panic!("no row `{name}`"))
}

fn click_row(h: &mut Harness<'static, App>, name: &str) {
    let at = row(h, name).center();
    h.hover_at(at);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(2);
}

fn drag(h: &mut Harness<'static, App>, name: &str, to: Pos2) {
    let from = row(h, name).center();
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=4 {
        h.hover_at(from + (to - from) * (i as f32 / 4.0));
        h.run_steps(1);
    }
    h.run_steps(1);
    h.drop_at(to);
    h.run_steps(3);
}

fn key(h: &mut Harness<'static, App>, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    h.run_steps(3);
}

fn undo(h: &mut Harness<'static, App>) {
    key(h, Modifiers::COMMAND, Key::Z);
}

fn redo(h: &mut Harness<'static, App>) {
    key(h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
}

fn save(h: &mut Harness<'static, App>) -> String {
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(3);
    std::fs::read_to_string(&h.state().doc.path).unwrap()
}

/// Rename the selected row.
fn rename_row(h: &mut Harness<'static, App>, name: &str) {
    h.state_mut().cmds.push(Cmd::Rename);
    h.run_steps(3);
    h.event(egui::Event::Text(name.into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
}

/// Give the Inspector's name field the keyboard: the topmost that says `was`.
fn focus_name(h: &mut Harness<'static, App>, was: &str) {
    let all = h.query_all_by_role(egui::accesskit::Role::TextInput);
    let mut named: Vec<_> = all.filter(|n| n.value().as_deref() == Some(was)).collect();
    named.sort_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y));
    named.first().expect("a name field").focus();
    h.run_steps(2);
}

/// Put the caret at the end of the Inspector's name and type.
fn type_in_name(h: &mut Harness<'static, App>, was: &str, more: &str) {
    focus_name(h, was);
    h.key_press(Key::End);
    for letter in more.chars() {
        h.event(egui::Event::Text(letter.into()));
        h.run_steps(2);
    }
}

/// What `scene check` says of the yard's file.
fn checked() -> Vec<String> {
    let lib = Library::load(Path::new(""));
    let mut check = Checker::new(Path::new(""), &lib);
    check.scene_file(Path::new(FILE));
    let problems = check.report.problems.iter();
    problems.map(|p| format!("{p:?}")).collect()
}

/// The kind the lever's block is of.
const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "lever", fields: [(key: "opens", default: Entities([]))]),
])"#;

fn said(h: &Harness<'static, App>, what: &str) -> bool {
    h.state().log.entries.iter().any(|l| l.text.contains(what))
}

/// A rename by the row: one step with its references, said in the log, and one
/// undo gives back the file as it was, byte for byte.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_rename_in_the_hierarchy_takes_its_references_along() {
    let files = [("assets/props.schema.ron", SCHEMA.to_string())];
    let Some((mut h, _tmp, repo)) = editor(&yard(), &files) else {
        return;
    };
    let file = save(&mut h);
    assert_eq!(checked(), [""; 0]);
    let before = h.state().doc.scene.clone();
    click_row(&mut h, "gate");
    rename_row(&mut h, "hatch");
    let then = ["yard/hatch", "yard/hatch/hinge", "guard"];
    assert_eq!(refs(&h, "lever"), then);
    assert!(said(&h, "2 references follow"));
    let after = h.state().doc.scene.clone();
    assert!(save(&mut h) != file);
    assert_eq!(checked(), [""; 0]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    assert_eq!(save(&mut h), file);
    redo(&mut h);
    assert!(h.state().doc.scene == after);

    // A name that would leave a reference naming two is not given.
    click_row(&mut h, "hatch");
    rename_row(&mut h, "lever");
    assert!(h.state().doc.scene == after);
    assert!(said(&h, "would be two"));
    leave_temp_project(&repo);
}

/// The Inspector's name writes each letter; the references follow once, when
/// the typing ends, by Enter, by a click elsewhere or by a save.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_rename_in_the_inspector_takes_its_references_along() {
    let Some((mut h, _tmp, repo)) = editor(&yard(), &[]) else {
        return;
    };
    let file = save(&mut h);
    let before = h.state().doc.scene.clone();
    let start = ["yard/gate", "yard/gate/hinge", "guard"];
    click_row(&mut h, "gate");
    type_in_name(&mut h, "gate", "-a");
    assert_eq!(refs(&h, "lever"), start, "not before the typing ends");
    key(&mut h, Modifiers::NONE, Key::Enter);
    let then = ["yard/gate-a", "yard/gate-a/hinge", "guard"];
    assert_eq!(refs(&h, "lever"), then);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    assert_eq!(save(&mut h), file);
    redo(&mut h);
    assert_eq!(refs(&h, "lever"), then);
    undo(&mut h);

    // Another row is clicked with the field still typed in.
    type_in_name(&mut h, "gate", "-b");
    click_row(&mut h, "guard");
    let then = ["yard/gate-b", "yard/gate-b/hinge", "guard"];
    assert_eq!(refs(&h, "lever"), then);
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // Saved with the field still typed in: the file has both.
    click_row(&mut h, "guard");
    type_in_name(&mut h, "guard", "-c");
    let text = save(&mut h);
    assert!(text.contains(r#""guard-c""#) && !text.contains(r#""guard""#));
    key(&mut h, Modifiers::NONE, Key::Enter);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert_eq!(save(&mut h), file);

    // A name that would leave a reference naming two: the old one stays.
    click_row(&mut h, "gate");
    focus_name(&mut h, "gate");
    key(&mut h, Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("lever".into()));
    h.run_steps(2);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert!(h.state().doc.scene == before);
    assert!(said(&h, "would be two"));
    leave_temp_project(&repo);
}

/// A row dragged to another parent or to the root takes its references along;
/// put in another order it changes none.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drag_takes_the_references_along() {
    let Some((mut h, _tmp, repo)) = editor(&yard(), &[]) else {
        return;
    };
    let file = save(&mut h);
    let before = h.state().doc.scene.clone();
    let to = row(&h, "guard").center();
    drag(&mut h, "gate", to);
    let then = ["guard/gate", "guard/gate/hinge", "guard"];
    assert_eq!(refs(&h, "lever"), then);
    assert!(said(&h, "2 references follow"));
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.can_undo(), "one step");
    assert_eq!(save(&mut h), file);
    redo(&mut h);
    assert_eq!(refs(&h, "lever"), then);
    undo(&mut h);
    assert!(h.state().doc.scene == before);

    // To the root: the empty area below the rows.
    let to = row(&h, "guard").center() + egui::vec2(0.0, 80.0);
    drag(&mut h, "gate", to);
    assert_eq!(refs(&h, "lever"), ["gate", "gate/hinge", "guard"]);
    undo(&mut h);

    // Another order among siblings.
    let to = row(&h, "gate");
    let to = egui::pos2(to.min.x + 44.0, to.min.y + 2.0);
    drag(&mut h, "lever", to);
    assert_eq!(h.state().doc.scene.entities[0].children[0].name, "lever");
    assert_eq!(refs(&h, "lever"), refs_of(&before));
    leave_temp_project(&repo);
}

fn refs_of(s: &Scene) -> Vec<String> {
    let e = &s.entities[0].children[1];
    let fields = e.blocks().flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

/// A part added to an instance is renamed like an entity, by its row and by the
/// Inspector's name.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_added_part_takes_its_references_along() {
    let mut inst = PrefabInstance::new("prefabs/stand");
    inst.overrides = vec![Override {
        added: vec![Entity::new("mine")],
        ..Default::default()
    }];
    let mut stand = Entity::new("stand");
    stand.prefab = Some(inst);
    let mut scene = Scene::new("yard");
    scene.entities = vec![stand, naming("lever", &["stand/stand/mine"])];
    let prefab = Prefab::new(Entity::new("stand")).to_ron();
    let files = [("prefabs/stand.prefab.ron", prefab)];
    let Some((mut h, _tmp, repo)) = editor(&scene, &files) else {
        return;
    };
    let file = save(&mut h);
    let before = h.state().doc.scene.clone();
    let mine = vec![0, PARTS, 0];
    h.state_mut().cmds.push(Cmd::Select(Some(mine)));
    h.run_steps(3);
    rename_row(&mut h, "yours");
    assert_eq!(refs(&h, "lever"), ["stand/stand/yours"]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert_eq!(save(&mut h), file);
    redo(&mut h);
    assert_eq!(refs(&h, "lever"), ["stand/stand/yours"]);
    undo(&mut h);

    type_in_name(&mut h, "mine", "2");
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(refs(&h, "lever"), ["stand/stand/mine2"]);
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert_eq!(save(&mut h), file);
    leave_temp_project(&repo);
}

/// A part of a level opened alone: the level's own file is not written, and is
/// named as still having the old path. In the level, both are one document.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn another_file_with_the_old_path_is_named() {
    let mut level = Scene::new("yard");
    level.parts = vec!["sheds".into()];
    level.entities = vec![naming("lever", &["shed", "shed/door"])];
    let mut sheds = Scene::new("sheds");
    sheds.entities = vec![with("shed", vec![Entity::new("door")])];
    let files = [("scenes/sheds.scene.ron", sheds.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(&level, &files) else {
        return;
    };
    let file = std::fs::read_to_string(FILE).unwrap();
    open(&mut h, "scenes/sheds.scene.ron");
    click_row(&mut h, "shed");
    rename_row(&mut h, "barn");
    assert!(said(
        &h,
        "`shed` is still named by the old path in: scenes/yard.scene.ron"
    ));
    assert_eq!(std::fs::read_to_string(FILE).unwrap(), file);
    undo(&mut h);

    // In the level: its own references follow, in whichever file.
    open(&mut h, FILE);
    click_row(&mut h, "shed");
    rename_row(&mut h, "barn");
    assert_eq!(refs(&h, "lever"), ["barn", "barn/door"]);
    leave_temp_project(&repo);
}

/// Moved to another file of the level, what was under another is a root there,
/// its references following.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn moved_to_another_file_the_references_follow() {
    let mut level = yard();
    level.parts = vec!["sheds".into()];
    let files = [("scenes/sheds.scene.ron", Scene::new("sheds").to_ron())];
    let Some((mut h, _tmp, repo)) = editor(&level, &files) else {
        return;
    };
    let part = || std::fs::read_to_string("scenes/sheds.scene.ron").unwrap();
    let files = (save(&mut h), part());
    let before = h.state().doc.scene.clone();
    h.state_mut()
        .cmds
        .push(Cmd::MoveToFile(vec![vec![0, 0]], 1));
    h.run_steps(3);
    assert_eq!(refs(&h, "lever"), ["gate", "gate/hinge", "guard"]);
    save(&mut h);
    assert!(part().contains("hinge"));
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert_eq!((save(&mut h), part()), files);
    redo(&mut h);
    assert_eq!(refs(&h, "lever"), ["gate", "gate/hinge", "guard"]);
    leave_temp_project(&repo);
}

/// A file that another program writes, seen by the editor.
fn written(h: &mut Harness<'static, App>, file: &str, text: &str) {
    std::fs::write(file, text).unwrap();
    for _ in 0..40 {
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `scene`'s entities by name path, in order.
fn paths(h: &Harness<'static, App>) -> Vec<String> {
    let scene = &h.state().doc.scene;
    let mut all = Vec::new();
    scene.walk(|p, _| all.extend(Refs::Scene.name(scene, p)));
    all
}

/// A level of two parts, `rocks` with one root before those of `sheds`: its
/// lever names the shed and its door.
fn two_parts() -> (Scene, Scene, Scene) {
    let mut level = Scene::new("yard");
    level.parts = vec!["rocks".into(), "sheds".into()];
    level.entities = vec![naming("lever", &["shed", "shed/door"])];
    let mut rocks = Scene::new("rocks");
    rocks.entities = vec![Entity::new("rock")];
    let mut sheds = Scene::new("sheds");
    let shed = with("shed", vec![Entity::new("door")]);
    sheds.entities = vec![shed, Entity::new("bin")];
    (level, rocks, sheds)
}

const ROCKS: &str = "scenes/rocks.scene.ron";
const SHEDS: &str = "scenes/sheds.scene.ron";

/// `rocks` with `name` before the rest, written by another program.
fn one_more(h: &mut Harness<'static, App>, rocks: &mut Scene, name: &str) {
    rocks.entities.insert(0, Entity::new(name));
    written(h, ROCKS, &rocks.to_ron());
}

/// Type into whatever has the keyboard.
fn type_on(h: &mut Harness<'static, App>) {
    h.event(egui::Event::Text("zz".into()));
    h.run_steps(3);
}

/// A part read again while a name is typed moves the roots after it: the name
/// is done first, of the entity it was typed for, and the typing does not go
/// on into another one.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_read_again_while_a_name_is_typed() {
    let (level, mut rocks, sheds) = two_parts();
    let files = [(ROCKS, rocks.to_ron()), (SHEDS, sheds.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(&level, &files) else {
        return;
    };
    let before = paths(&h);
    click_row(&mut h, "shed");
    type_in_name(&mut h, "shed", "-a");
    one_more(&mut h, &mut rocks, "pebble");
    // (The field is left: what is typed now is nobody's.)
    type_on(&mut h);
    let then = ["lever", "pebble", "rock", "shed-a", "shed-a/door", "bin"];
    assert_eq!(paths(&h), then);
    assert_eq!(refs(&h, "lever"), ["shed-a", "shed-a/door"]);
    // The reload is a step of its own, over the rename.
    undo(&mut h);
    let renamed = ["lever", "rock", "shed-a", "shed-a/door", "bin"];
    assert_eq!(paths(&h), renamed);
    assert_eq!(refs(&h, "lever"), ["shed-a", "shed-a/door"]);
    undo(&mut h);
    assert_eq!(paths(&h), before);
    assert_eq!(refs(&h, "lever"), ["shed", "shed/door"]);
    leave_temp_project(&repo);
}

/// Closing with the name still typed in: what the question's Save writes has
/// the references, whether a tab is closed or the editor is left.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn closing_while_a_name_is_typed() {
    let other = Scene::new("other").to_ron();
    let files = [("scenes/other.scene.ron", other)];
    let Some((mut h, tmp, repo)) = editor(&yard(), &files) else {
        return;
    };
    let on_disk = || std::fs::read_to_string(tmp.path().join(FILE)).unwrap();

    // The tab: another document is opened over it first.
    click_row(&mut h, "gate");
    type_in_name(&mut h, "gate", "-a");
    h.state_mut()
        .cmds
        .push(Cmd::OpenScene("scenes/other.scene.ron".into()));
    h.run_steps(3);
    let tabs = &h.state().open_docs;
    let at = tabs.iter().position(|d| d.path == Path::new(FILE));
    h.state_mut().cmds.push(Cmd::CloseScene(at.unwrap()));
    h.run_steps(3);
    click(&mut h, "Save");
    h.run_steps(3);
    let text = on_disk();
    assert!(text.contains(r#""yard/gate-a/hinge""#), "{text}");

    // The editor, asked to be left by what is no command.
    open(&mut h, FILE);
    click_row(&mut h, "gate-a");
    type_in_name(&mut h, "gate-a", "-b");
    let ctx = h.ctx.clone();
    h.state_mut().leave(&ctx, Leave::Launcher);
    h.run_steps(3);
    click(&mut h, "Save");
    h.run_steps(3);
    assert!(h.state().close_project);
    let text = on_disk();
    assert!(text.contains(r#""yard/gate-a-b/hinge""#), "{text}");
    leave_temp_project(&repo);
}

/// A reference that named two entities names one after a rename: the log says
/// so, and nothing is written over it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_reference_that_gains_a_target_is_said() {
    let twins = vec![Entity::new("gate"), Entity::new("gate")];
    let mut scene = Scene::new("yard");
    scene.entities = vec![with("yard", twins), naming("lever", &["yard/gate"])];
    let Some((mut h, _tmp, repo)) = editor(&scene, &[]) else {
        return;
    };
    click_row(&mut h, "gate");
    rename_row(&mut h, "hatch");
    assert_eq!(h.state().doc.scene.entities[0].children[0].name, "hatch");
    assert_eq!(refs(&h, "lever"), ["yard/gate"]);
    assert!(said(&h, "has a target now: `yard/gate` of `lever`"));
    leave_temp_project(&repo);
}

/// Does the Inspector's name field have the keyboard?
fn in_name(h: &Harness<'static, App>) -> bool {
    let field = h.state().name_field.expect("a name field drawn");
    h.ctx.memory(|m| m.has_focus(field))
}

/// The same with nothing typed yet, and after a save: the field gives the
/// keyboard up all the same. A rename in a row of the Hierarchy is done first.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_read_again_takes_the_keyboard_from_a_name() {
    let (level, mut rocks, sheds) = two_parts();
    let files = [(ROCKS, rocks.to_ron()), (SHEDS, sheds.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(&level, &files) else {
        return;
    };
    click_row(&mut h, "shed");
    focus_name(&mut h, "shed");
    assert!(in_name(&h));
    one_more(&mut h, &mut rocks, "pebble");
    type_on(&mut h);
    let then = ["lever", "pebble", "rock", "shed", "shed/door", "bin"];
    assert_eq!(paths(&h), then);

    click_row(&mut h, "shed");
    type_in_name(&mut h, "shed", "-a");
    save(&mut h);
    assert!(h.state().naming.is_none(), "the save ends the typing");
    assert!(in_name(&h), "and leaves the caret");
    one_more(&mut h, &mut rocks, "moss");
    type_on(&mut h);
    let then = ["lever", "moss", "pebble", "rock", "shed-a", "shed-a/door"];
    assert_eq!(paths(&h)[..6], then);
    assert_eq!(refs(&h, "lever"), ["shed-a", "shed-a/door"]);

    click_row(&mut h, "shed-a");
    h.state_mut().cmds.push(Cmd::Rename);
    h.run_steps(3);
    h.event(egui::Event::Text("shed-b".into()));
    h.run_steps(2);
    one_more(&mut h, &mut rocks, "fern");
    key(&mut h, Modifiers::NONE, Key::Enter);
    let then = ["lever", "fern", "moss", "pebble", "rock", "shed-b"];
    assert_eq!(paths(&h)[..6], then);
    assert_eq!(refs(&h, "lever"), ["shed-b", "shed-b/door"]);
    leave_temp_project(&repo);
}

/// So does the field when what reads a part of the level in front is a save of
/// another tab.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_save_of_another_tab_takes_the_keyboard_from_a_name() {
    let (mut level, _, sheds) = two_parts();
    level.parts = vec!["sheds".into()];
    let files = [(SHEDS, sheds.to_ron())];
    let Some((mut h, _tmp, repo)) = editor(&level, &files) else {
        return;
    };
    open(&mut h, SHEDS);
    let cart = Entity::new("cart");
    h.state_mut().doc.scene.entities.insert(0, cart);
    h.run_steps(3);
    open(&mut h, FILE);
    click_row(&mut h, "shed");
    focus_name(&mut h, "shed");
    assert!(in_name(&h));
    h.state_mut().cmds.push(Cmd::SaveAll);
    h.run_steps(4);
    type_on(&mut h);
    let then = ["lever", "cart", "shed", "shed/door", "bin"];
    assert_eq!(paths(&h), then);
    leave_temp_project(&repo);
}

/// `stand`, an instance of the prefab `of` with two parts added, `yours` and
/// `mine`, and a lever that names `mine`.
fn stand_with_parts(of: &str) -> Scene {
    let mut inst = PrefabInstance::new(of);
    inst.overrides = vec![Override {
        added: vec![Entity::new("yours"), Entity::new("mine")],
        ..Default::default()
    }];
    let mut stand = Entity::new("stand");
    stand.prefab = Some(inst);
    let mut scene = Scene::new("yard");
    scene.entities = vec![stand, naming("lever", &["stand/stand/mine"])];
    scene
}

/// Where `mine` is in [`stand_with_parts`].
const MINE: [usize; 3] = [0, PARTS, 1];

/// The names of the three parts there are once the prefab has one.
fn three_parts(h: &mut Harness<'static, App>) -> Vec<String> {
    let app = h.state_mut();
    (0..3).filter_map(|i| app.name_at(&[0, PARTS, i])).collect()
}

/// The prefab of the stand with one part, as another program writes it.
fn with_a_post() -> Prefab {
    Prefab::new(with("stand", vec![Entity::new("post")]))
}

/// `mine` is being named, in the Inspector and then in its row, when the file
/// its instance's parts come from is saved with one part more: the path it had
/// is `yours` from then on.
fn a_part_is_named_while_its_prefab_is_read_again(of: &str) {
    let plain = Prefab::new(Entity::new("stand")).to_ron();
    let mut tall = Prefab::new(Entity::new("stand"));
    tall.base = Some(PrefabInstance::new("prefabs/stand"));
    let files = [
        ("prefabs/stand.prefab.ron", plain.clone()),
        ("prefabs/tall.prefab.ron", tall.to_ron()),
    ];
    let scene = stand_with_parts(of);
    let Some((mut h, _tmp, repo)) = editor(&scene, &files) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(Some(MINE.to_vec())));
    h.run_steps(3);
    type_in_name(&mut h, "mine", "2");
    let more = with_a_post().to_ron();
    written(&mut h, "prefabs/stand.prefab.ron", &more);
    assert_eq!(h.state_mut().name_at(&MINE).as_deref(), Some("yours"));
    assert!(!in_name(&h), "the field lets go");
    type_on(&mut h);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_ne!(refs(&h, "lever"), ["stand/stand/yours"], "another part's");
    assert_eq!(refs(&h, "lever"), ["stand/stand/mine2"]);
    assert_eq!(three_parts(&mut h), ["post", "yours", "mine2"]);

    // In the row, with the prefab read back without the part.
    let mine = vec![0, PARTS, 2];
    h.state_mut().cmds.push(Cmd::Select(Some(mine)));
    h.run_steps(3);
    h.state_mut().cmds.push(Cmd::Rename);
    h.run_steps(3);
    h.event(egui::Event::Text("his".into()));
    h.run_steps(2);
    written(&mut h, "prefabs/stand.prefab.ron", &plain);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(refs(&h, "lever"), ["stand/stand/his"]);
    assert_eq!(three_parts(&mut h), ["yours", "his"]);

    // Nothing typed yet: the field lets go all the same.
    focus_name(&mut h, "his");
    assert!(in_name(&h));
    written(&mut h, "prefabs/stand.prefab.ron", &more);
    assert!(!in_name(&h), "the field lets go");
    type_on(&mut h);
    assert_eq!(three_parts(&mut h), ["post", "yours", "his"]);
    assert_eq!(refs(&h, "lever"), ["stand/stand/his"]);
    leave_temp_project(&repo);
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_named_while_its_prefab_is_read_again() {
    a_part_is_named_while_its_prefab_is_read_again("prefabs/stand");
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_named_while_the_base_of_its_variant_is_read_again() {
    a_part_is_named_while_its_prefab_is_read_again("prefabs/tall");
}

/// The second guard, the library changed by another road than the watcher:
/// the name ends on the path, another part is at it, and nothing follows.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_name_whose_part_moved_is_not_followed() {
    let plain = Prefab::new(Entity::new("stand")).to_ron();
    let files = [("prefabs/stand.prefab.ron", plain)];
    let scene = stand_with_parts("prefabs/stand");
    let Some((mut h, _tmp, repo)) = editor(&scene, &files) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(Some(MINE.to_vec())));
    h.run_steps(3);
    type_in_name(&mut h, "mine", "2");
    let more = with_a_post();
    h.state_mut()
        .lib
        .insert_prefab("prefabs/stand".to_string(), more);
    h.run_steps(3);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(h.state_mut().name_at(&MINE).as_deref(), Some("yours"));
    assert_eq!(refs(&h, "lever"), ["stand/stand/mine"]);
    assert_eq!(three_parts(&mut h), ["post", "yours", "mine2"]);
    assert!(said(&h, "moved while `mine2` was typed"));
    leave_temp_project(&repo);
}
