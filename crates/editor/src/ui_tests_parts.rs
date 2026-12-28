//! Headless flows of a level in several files (issue #337, ADR 0105): a row
//! per file in the Hierarchy, what a save writes, what comes from outside.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use std::path::Path;

use eframe::egui::{self, Vec2, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use crate::app::{App, Cmd, Tab};
use crate::ui_tests::{
    click, evidence, find, leave_temp_project, press, temp_project_app_with, wait_for,
};
use crate::ui_tests_tools::no_errors;

type Ui = Harness<'static, App>;

const WIDE: Vec2 = Vec2::new(1600.0, 1000.0);
const ISLE: &str = "scenes/isle.scene.ron";
const NORTH: &str = "scenes/north.scene.ron";
const SOUTH: &str = "scenes/isle/south.scene.ron";

/// Three files: two crates and a group, each in a file.
const FILES: [(&str, &str); 3] = [
    (
        ISLE,
        r#"(version: 17, name: "isle", parts: ["north", "isle/south"], entities: [
    // Where the player starts.
    (name: "gate", model: Some((path: "models/crate"))),
])"#,
    ),
    (
        NORTH,
        r#"(version: 11, name: "north", entities: [
    // The tower.
    (name: "tower", model: Some((path: "models/crate")), transform: (pos: (2.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), children: [(name: "bell")]),
])"#,
    ),
    (
        SOUTH,
        r#"(version: 11, name: "south", entities: [
    (name: "pier", children: [(name: "rope")]),
    (name: "boat", model: Some((path: "models/crate", material: Some("materials/no-such")))),
])"#,
    ),
];

fn write_isle(project: &Path) {
    std::fs::create_dir_all(project.join("scenes/isle")).unwrap();
    for (file, text) in FILES {
        std::fs::write(project.join(file), text).unwrap();
    }
}

/// The editor on the isle, the Hierarchy showing.
fn isle(size: Vec2) -> Option<(Ui, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = temp_project_app_with(size, |_, project| write_isle(project))?;
    h.state_mut().cmds.push(Cmd::OpenScene(ISLE.into()));
    h.run_steps(4);
    assert_eq!(h.state().doc.path, Path::new(ISLE));
    no_errors(&h);
    Some((h, tmp, repo))
}

fn run(h: &mut Ui, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(3);
}

fn at(h: &Ui, name: &str) -> Vec<usize> {
    find(&h.state().doc.scene, name)
}

/// Which file the entity `name` is in.
fn whose(h: &Ui, name: &str) -> usize {
    h.state().doc.whose(&at(h, name))
}

/// Is there a row for `name` in the Hierarchy?
fn row(h: &Ui, name: &str) -> bool {
    let mut rows = h.query_all_by_role_and_label(Role::Button, name);
    rows.next().is_some() || h.query_all_by_label(name).next().is_some()
}

/// The files whose text is not the one they started with.
fn changed_on_disk() -> Vec<&'static str> {
    let other = |(file, text): &&(&str, &str)| std::fs::read_to_string(file).unwrap() != *text;
    FILES.iter().filter(other).map(|(file, _)| *file).collect()
}

fn save(h: &mut Ui) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.run_steps(4);
    assert!(!h.state().doc.dirty());
}

/// Each file is a row over its own roots; the one clicked takes what is
/// created, and a save writes that file only.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_level_shows_its_files_and_saves_the_one_edited() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let top = |h: &Ui, name: &str| h.get_by_label(name).rect().min.y;
    let rows = [
        "File isle",
        "gate",
        "File north",
        "tower",
        "bell",
        "File isle/south",
        "pier",
        "rope",
        "boat",
    ];
    let tops: Vec<f32> = rows.iter().map(|name| top(&h, name)).collect();
    assert!(tops.is_sorted() && tops[0] < tops[8], "{tops:?}");
    evidence(&mut h, "level-files.png");
    save(&mut h);
    assert!(changed_on_disk().is_empty(), "nothing to save");

    click(&mut h, "File north");
    assert_eq!(h.state().doc.active_part(), 1);
    run(&mut h, Cmd::CreateEmpty(false));
    assert_eq!(whose(&h, "empty"), 1);
    assert!(top(&h, "empty") < top(&h, "File isle/south"));
    assert_eq!(h.state().unsaved(), [NORTH]);
    save(&mut h);
    assert_eq!(changed_on_disk(), [NORTH]);
    let north = std::fs::read_to_string(NORTH).unwrap();
    assert!(north.contains("// The tower.") && north.contains("\"empty\""));

    // A child of another file's entity is in that file.
    let pier = at(&h, "pier");
    run(&mut h, Cmd::Select(Some(pier)));
    run(&mut h, Cmd::CreateEmpty(true));
    assert_eq!(h.state().unsaved(), [SOUTH]);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    assert!(h.state().unsaved().is_empty());

    // Closed, a file is its row alone; what is selected elsewhere opens it.
    let north = crate::panels::hierarchy::file_row(1);
    h.state_mut().collapsed.insert(north.clone());
    h.run_steps(2);
    assert!(!row(&h, "tower") && row(&h, "pier"));
    let bell = at(&h, "bell");
    let app = h.state_mut();
    app.open_ancestors(&bell);
    h.run_steps(2);
    assert!(row(&h, "bell"));
    // The filter lists the files that have a match, closed ones too.
    h.state_mut().collapsed.insert(north);
    h.state_mut().hierarchy_filter = "bell".into();
    h.run_steps(2);
    assert!(row(&h, "File north") && row(&h, "bell"));
    assert!(!row(&h, "File isle") && !row(&h, "File isle/south"));
    no_errors(&h);
    drop(h);
    leave_temp_project(&repo);
}

/// Entities go to another file by the row's menu, by a drop on the file's
/// row, and back by one undo.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_entity_goes_to_another_file() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    h.get_by_label("boat").click_secondary();
    h.run_steps(3);
    press(&mut h, Role::Button, "Move to file");
    evidence(&mut h, "level-move-to-file.png");
    press(&mut h, Role::Button, "north");
    egui::Popup::close_all(&h.ctx);
    h.run_steps(3);
    assert_eq!(whose(&h, "boat"), 1);
    let mut unsaved = h.state().unsaved();
    unsaved.sort();
    assert_eq!(unsaved, [SOUTH, NORTH]);

    // Dragged: a child too, with the rest of the selection it is in.
    let (rope, gate) = (at(&h, "rope"), at(&h, "gate"));
    run(&mut h, Cmd::SelectMany(vec![rope, gate]));
    let from = h.get_by_label("rope").rect().center();
    let to = h.get_by_label("File north").rect().center();
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
    h.drop_at(to);
    h.run_steps(3);
    assert_eq!((whose(&h, "rope"), whose(&h, "gate")), (1, 1));
    assert_eq!(at(&h, "rope").len(), 1);
    assert_eq!(h.state().doc.selection().len(), 2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    assert_eq!((whose(&h, "rope"), whose(&h, "gate")), (2, 0));
    save(&mut h);
    let mut wrote = changed_on_disk();
    wrote.sort();
    assert_eq!(wrote, [SOUTH, NORTH], "the level's own file has no change");
    assert!(std::fs::read_to_string(NORTH).unwrap().contains("boat"));
    drop(h);
    leave_temp_project(&repo);
}

/// A file put away is out of the views, the picking and "Select All", and
/// its unsaved edits are saved with the others.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_file_put_away_is_not_drawn_and_is_saved() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let drawn = |h: &Ui| {
        let items = h.state().resolved.items.iter();
        let mut names: Vec<_> = items
            .filter(|i| i.model.is_some())
            .map(|i| h.state().doc.scene.get(&i.owner).unwrap().name.clone())
            .collect();
        names.sort();
        names
    };
    assert_eq!(drawn(&h), ["boat", "gate", "tower"]);
    let tower = at(&h, "tower");
    let e = h.state_mut().doc.scene.get_mut(&tower).unwrap();
    e.transform.pos[1] = 5.0;
    run(&mut h, Cmd::Select(Some(tower)));
    press(&mut h, Role::Button, "Put away north");
    assert_eq!(drawn(&h), ["boat", "gate"]);
    assert!(!row(&h, "tower") && row(&h, "File north"));
    assert_eq!(h.state().doc.selected, None);
    run(&mut h, Cmd::SelectAll);
    let selected = h.state().doc.selection();
    assert!(selected.iter().all(|p| !h.state().doc.is_away(p)));
    assert_eq!(selected.len(), 3, "gate, pier and boat");
    evidence(&mut h, "level-put-away.png");
    save(&mut h);
    assert_eq!(changed_on_disk(), [NORTH]);
    press(&mut h, Role::Button, "Bring back north");
    assert_eq!(drawn(&h), ["boat", "gate", "tower"]);
    let e = at(&h, "tower");
    let e = h.state().doc.scene.get(&e).unwrap();
    assert_eq!(e.transform.pos[1], 5.0);
    drop(h);
    leave_temp_project(&repo);
}

/// A scene becomes a level of two files by the dialog, the second file made
/// by the save; off the list again, its file stays.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_file_is_added_to_a_level_and_taken_off() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let type_in = |h: &mut Ui, text: &str| {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text(text.into()));
        h.run_steps(3);
    };
    run(&mut h, Cmd::Open(crate::dialogs::Dialog::new_part()));
    type_in(&mut h, "north");
    assert!(row(&h, "`north` is a part of this level already"));
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_some(), "not taken");
    type_in(&mut h, "caves");
    evidence(&mut h, "level-add-file.png");
    press(&mut h, Role::Button, "Add");
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().doc.scene.parts.len(), 3);
    run(&mut h, Cmd::CreateEmpty(false));
    assert_eq!(whose(&h, "empty"), 3);
    let caves = Path::new("scenes/caves.scene.ron");
    assert!(!caves.exists());
    // Not with edits nobody saved.
    run(&mut h, Cmd::RemovePart(2));
    assert_eq!(h.state().doc.scene.parts.len(), 3);
    save(&mut h);
    assert!(caves.is_file());
    assert_eq!(changed_on_disk(), [ISLE]);
    run(&mut h, Cmd::RemovePart(2));
    assert!(!row(&h, "File caves") && !row(&h, "empty"));
    save(&mut h);
    let own = std::fs::read_to_string(ISLE).unwrap();
    assert!(!own.contains("caves") && own.contains("// Where the player starts."));
    assert!(caves.is_file());
    drop(h);
    leave_temp_project(&repo);
}

/// The Problems tab has one row for a part's mistake, and a click leads to
/// the entity in the level, from another scene too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_problem_in_a_part_leads_to_its_entity() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let check = |h: &mut Ui| {
        h.state_mut().check_files(vec![ISLE.into()]);
        wait_for(h, "the check", |a| {
            !a.problems.running() && a.problems.checked.is_some()
        });
    };
    let rows = |h: &Ui| {
        let app = h.state();
        let mut all = app.problems(0..app.problems_count());
        all.retain(|r| r.message.contains("materials/no-such"));
        all
    };
    check(&mut h);
    let boat = at(&h, "boat");
    assert_eq!(rows(&h).len(), 1, "{:#?}", rows(&h));
    assert_eq!(rows(&h)[0].entity, Some(boat.clone()));
    run(&mut h, Cmd::FocusTab(Tab::Problems));
    run(&mut h, Cmd::Select(None));
    // (The row, with its icon: the Console has the message too.)
    click(&mut h, "  boat: unknown material `materials/no-such`");
    h.run_steps(3);
    assert_eq!(h.state().doc.selected, Some(boat.clone()));

    // From another scene: the check says the part's file and its place there.
    run(&mut h, Cmd::OpenScene("scenes/showcase.scene.ron".into()));
    let said = rows(&h);
    assert_eq!(said.len(), 1, "{said:#?}");
    assert_eq!(said[0].file.as_deref(), Some(Path::new(SOUTH)));
    assert_eq!(said[0].entity, Some(vec![1]));
    let row = said[0].clone();
    h.state_mut().go_to_problem(&row);
    h.run_steps(6);
    assert_eq!(
        h.state().doc.path,
        Path::new(ISLE),
        "the level, not the part alone"
    );
    assert_eq!(h.state().doc.selected, Some(boat));
    drop(h);
    leave_temp_project(&repo);
}

/// Another program writes a part while another part has unsaved edits: the
/// one is read, the others stay; a part with edits here is left as it is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_written_outside_is_read_alone() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let boat = at(&h, "boat");
    h.state_mut().doc.scene.get_mut(&boat).unwrap().name = "raft".into();
    h.run_steps(3);
    std::fs::write(NORTH, FILES[1].1.replace("tower", "beacon")).unwrap();
    let has = |a: &App, name: &str| {
        let mut there = false;
        a.doc.scene.walk(|_, e| there |= e.name == name);
        there
    };
    wait_for(&mut h, "the part", |a| has(a, "beacon"));
    assert!(has(h.state(), "raft"));
    assert_eq!(h.state().unsaved(), [SOUTH]);
    // Over unsaved edits nothing is read.
    std::fs::write(SOUTH, FILES[2].1.replace("pier", "quay")).unwrap();
    wait_for(&mut h, "the warning", |a| {
        a.log.entries.iter().any(|l| l.text.contains("south"))
    });
    assert!(has(h.state(), "raft") && !has(h.state(), "quay"));
    // The level's own file: its list changes.
    std::fs::write(ISLE, FILES[0].1.replace("\"north\", ", "")).unwrap();
    wait_for(&mut h, "the list", |a| a.doc.scene.parts.len() == 1);
    assert!(has(h.state(), "raft") && !has(h.state(), "beacon"));
    assert_eq!(whose(&h, "raft"), 1);
    drop(h);
    leave_temp_project(&repo);
}

/// The rows of the files fit the smallest window.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_files_of_a_level_fit() {
    let size = Vec2::new(960.0, 600.0);
    let Some((mut h, _tmp, repo)) = isle(size) else {
        return;
    };
    h.state_mut().doc.set_away(0, true);
    h.run_steps(3);
    crate::layout_audit::assert_clean(&mut h, size, true, "a level in several files");
    run(&mut h, Cmd::Open(crate::dialogs::Dialog::new_part()));
    crate::layout_audit::assert_clean(&mut h, size, true, "add a file");
    drop(h);
    leave_temp_project(&repo);
}

/// An editor dies with edits in two files of a level: the next one offers
/// both, by file, and brings each back where it was.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_dead_editor_offers_each_file_of_a_level() {
    let Some((h, tmp, repo)) = isle(WIDE) else {
        return;
    };
    drop(h);
    // SAFETY: --ignored --test-threads=1 only.
    unsafe { std::env::set_var("TRINO_EDITOR_SCENE", ISLE) };
    let mut h = crate::ui_tests_problems::start(WIDE);
    assert_eq!(h.state().doc.path, Path::new(ISLE), "opened by the start");
    for (old, new) in [("gate", "arch"), ("bell", "gong")] {
        let path = at(&h, old);
        h.state_mut().doc.scene.get_mut(&path).unwrap().name = new.into();
        h.run_steps(3);
    }
    h.state_mut().keep_unsaved();
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);

    let mut h = crate::ui_tests_problems::start(WIDE);
    let left = h.state().left.iter();
    let mut files: Vec<_> = left.map(|l| l.path.clone()).collect();
    files.sort();
    assert_eq!(files, [Path::new(ISLE), Path::new(NORTH)]);
    evidence(&mut h, "level-recover.png");
    press(&mut h, Role::Button, "Recover");
    h.run_steps(4);
    assert_eq!(h.state().doc.path, Path::new(ISLE), "in the level");
    assert_eq!((whose(&h, "arch"), whose(&h, "gong")), (0, 1));
    let mut unsaved = h.state().unsaved();
    unsaved.sort();
    assert_eq!(unsaved, [ISLE, NORTH]);
    assert!(changed_on_disk().is_empty(), "not saved by coming back");
    save(&mut h);
    assert_eq!(changed_on_disk(), [ISLE, NORTH]);
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);
    let h = crate::ui_tests_problems::start(WIDE);
    assert!(h.state().left.is_empty(), "all of it was saved");
    drop(h);
    drop(tmp);
    leave_temp_project(&repo);
}
