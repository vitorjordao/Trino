//! Headless flows of a level in several files (issue #337, ADR 0105): a row
//! per file in the Hierarchy, what a save writes, what comes from outside.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use std::path::Path;

use eframe::egui::{self, Vec2, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use trino_platform_pc::SimProfile;
use trino_scene::{Entity, Override, Prefab, PrefabInstance, Scene};

use crate::app::{App, Cmd, Tab};
use crate::parts::PARTS;
use crate::ui_tests::{
    click, evidence, find, leave_temp_project, press, temp_project_app_with, wait_for, wait_up_to,
};
use crate::ui_tests_tools::{crate_at, drag, no_errors};

type Ui = Harness<'static, App>;

const WIDE: Vec2 = Vec2::new(1600.0, 1000.0);
const ISLE: &str = "scenes/isle.scene.ron";
const NORTH: &str = "scenes/north.scene.ron";
const SOUTH: &str = "scenes/isle/south.scene.ron";
/// One that the tests add.
const CAVES: &str = "scenes/caves.scene.ron";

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
    isle_with(size, |_| {})
}

/// The same with files `edit` changed in the project first.
fn isle_with(
    size: Vec2,
    edit: impl Fn(&Path),
) -> Option<(Ui, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = temp_project_app_with(size, |_, project| {
        write_isle(project);
        edit(project);
    })?;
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
    assert_eq!(drawn(&h), ["boat", "gate", "tower"]);
    let tower = at(&h, "tower");
    let e = h.state_mut().doc.scene.get_mut(&tower).unwrap();
    e.transform.pos[1] = 5.0;
    run(&mut h, Cmd::Select(Some(tower)));
    press(&mut h, Role::Button, "Put away north");
    assert_eq!(drawn(&h), ["boat", "gate"]);
    assert!(!row(&h, "tower") && row(&h, "File north"));
    assert_eq!(h.state().doc.sel.active(), None);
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
    let caves = Path::new(CAVES);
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

/// One file in two tabs, as a part of the level and as a scene of its own: a
/// save in either is seen in the other.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_save_is_seen_in_the_other_tab_that_has_the_file() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    for (tab, other, old, new) in [(NORTH, ISLE, "bell", "gong"), (ISLE, NORTH, "gong", "horn")] {
        run(&mut h, Cmd::OpenScene(tab.into()));
        let path = at(&h, old);
        h.state_mut().doc.scene.get_mut(&path).unwrap().name = new.into();
        h.run_steps(3);
        save(&mut h);
        run(&mut h, Cmd::OpenScene(other.into()));
        assert_eq!(h.state().doc.path, Path::new(other));
        assert!(!at(&h, new).is_empty(), "{new} in {other}");
        assert!(!h.state().doc.dirty(), "{other} has what its file has");
    }
    assert_eq!(changed_on_disk(), [NORTH]);
    drop(h);
    leave_temp_project(&repo);
}

/// A copy of a level lists the same files, so it goes in the same folder.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_level_is_saved_under_another_name_beside_its_files() {
    const BAY: &str = "scenes/isle/bay.scene.ron";
    let bay = r#"(version: 17, name: "bay", parts: ["south"], entities: [])"#;
    let Some((mut h, _tmp, repo)) = isle_with(WIDE, |project| {
        std::fs::write(project.join(BAY), bay).unwrap();
    }) else {
        return;
    };
    run(&mut h, Cmd::OpenScene(BAY.into()));
    run(&mut h, Cmd::SaveSceneAs("bay-by-night".into()));
    assert_eq!(h.state().doc.path, Path::new(BAY), "refused");
    assert_eq!(h.state().doc.scene.name, "bay");
    let said = h.state().log.entries.back().unwrap().text.clone();
    assert!(said.contains(&format!("beside {BAY}")), "{said}");
    assert!(!Path::new("scenes/bay-by-night.scene.ron").exists());
    run(&mut h, Cmd::OpenScene(ISLE.into()));
    run(&mut h, Cmd::SaveSceneAs("isle-by-night".into()));
    let copy = Path::new("scenes/isle-by-night.scene.ron");
    assert_eq!(h.state().doc.path, copy);
    let level = Scene::load(copy).unwrap();
    let mine = Scene::load(Path::new(ISLE)).unwrap();
    let names = |s: &Scene| -> Vec<String> { s.entities.iter().map(|e| e.name.clone()).collect() };
    assert_eq!(names(&level), names(&mine));
    assert!(changed_on_disk().is_empty());
    // A file the system refuses leaves the scene as it was, its name too.
    run(&mut h, Cmd::SaveSceneAs("a".repeat(300)));
    assert_eq!(h.state().doc.path, copy, "not written");
    assert_eq!(h.state().doc.scene.name, "isle-by-night");
    drop(h);
    leave_temp_project(&repo);
}

/// The Problems tab has one row for a part's mistake, and a click leads to
/// the entity in the level, from another scene too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_problem_in_a_part_leads_to_its_entity() {
    // Two boats, the mistake in the second: its name alone leads to the first.
    let Some((mut h, _tmp, repo)) = isle_with(WIDE, |project| {
        let south = project.join(SOUTH);
        let text = std::fs::read_to_string(&south).unwrap();
        let two = text.replace(
            "    (name: \"boat\",",
            "    (name: \"boat\"),\n    (name: \"boat\",",
        );
        std::fs::write(south, two).unwrap();
    }) else {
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
    let boat = vec![at(&h, "boat")[0] + 1];
    assert_eq!(rows(&h).len(), 1, "{:#?}", rows(&h));
    let place = |r: &crate::panels::problems::Row| (r.file.clone(), r.entity.clone());
    assert_eq!(place(&rows(&h)[0]), (Some(SOUTH.into()), Some(vec![2])));
    run(&mut h, Cmd::FocusTab(Tab::Problems));
    run(&mut h, Cmd::Select(None));
    // (The row, with its icon: the Console has the message too.)
    click(&mut h, "  boat: unknown material `materials/no-such`");
    h.run_steps(3);
    assert_eq!(h.state().doc.sel.active(), Some(&boat));

    // From another scene: the check says the part's file and its place there.
    run(&mut h, Cmd::OpenScene("scenes/showcase.scene.ron".into()));
    let said = rows(&h);
    assert_eq!(said.len(), 1, "{said:#?}");
    assert_eq!(said[0].file.as_deref(), Some(Path::new(SOUTH)));
    assert_eq!(said[0].entity, Some(vec![2]));
    let row = said[0].clone();
    h.state_mut().go_to_problem(&row);
    h.run_steps(6);
    assert_eq!(
        h.state().doc.path,
        Path::new(ISLE),
        "the level, not the part alone"
    );
    assert_eq!(h.state().doc.sel.active(), Some(&boat));
    drop(h);
    leave_temp_project(&repo);
}

/// What a part asks for is loaded with the level: the Memory tab, the check of
/// the groups and the Game view's line say so.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn what_every_file_asks_for_is_counted() {
    let Some((mut h, _tmp, repo)) = isle_with(WIDE, |project| {
        let north = project.join(NORTH);
        let text = std::fs::read_to_string(&north).unwrap();
        let asks = r#"requires: ["boot", "strider", "night"], entities: ["#;
        std::fs::write(north, text.replace("entities: [", asks)).unwrap();
    }) else {
        return;
    };
    run(&mut h, Cmd::FocusTab(Tab::Memory));
    let loads = "isle loads boot + strider + night";
    assert_eq!(h.query_all_by_label(loads).count(), 1);
    let app = h.state_mut();
    let ctx = egui::Context::default();
    let said = app.groups.scene_problems(&ctx, &app.doc, &app.lib);
    assert!(
        said.iter().any(|p| p.contains("names group `night`")),
        "{said:#?}"
    );

    // So does the level as code, which is the file's bake.
    let out = std::env::current_dir().unwrap().join("target/isle.rs");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    run(&mut h, Cmd::Export(out.clone()));
    let lib = &h.state().lib;
    let one = Scene::load(Path::new(ISLE)).unwrap();
    let code = trino_scene::codegen::to_rust(&one, lib).0;
    assert!(code.contains("pub const REQUIRES"));
    assert_eq!(std::fs::read_to_string(out).unwrap(), code);

    // The line over the Game view of an N64.
    let base = trino_core::HwTier::Base;
    let app = h.state_mut();
    app.game_view
        .set_profile_tier(SimProfile::N64, base, &app.project);
    run(&mut h, Cmd::FocusTab(Tab::Game));
    wait_up_to(&mut h, 240, "the memory plans", |a| {
        a.groups.ready_plans().is_some()
    });
    h.run_steps(3);
    let plans = h.state().groups.ready_plans().unwrap().to_vec();
    let n64 = plans
        .iter()
        .find(|p| p.platform == trino_asset_pipeline::Platform::N64 && p.tier == base)
        .unwrap();
    let line = |groups: &[&str]| crate::budget::assets_ram_line("N64", n64, groups).0;
    let (own, all) = (line(&["boot"]), line(&["boot", "strider", "night"]));
    assert_ne!(own, all, "the strider weighs something");
    let painted: Vec<String> = h
        .output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .filter(|t| t.starts_with("N64 assets"))
        .collect();
    assert_eq!(painted, [all]);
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
    // And a new one, which the level's file on disk does not list yet.
    run(&mut h, Cmd::AddPart("caves".into()));
    run(&mut h, Cmd::CreateEmpty(false));
    h.state_mut().keep_unsaved();
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);

    let mut h = crate::ui_tests_problems::start(WIDE);
    let left = h.state().left.iter();
    let mut files: Vec<_> = left.map(|l| l.path.clone()).collect();
    files.sort();
    assert_eq!(files, [CAVES, ISLE, NORTH].map(Path::new));
    evidence(&mut h, "level-recover.png");
    press(&mut h, Role::Button, "Recover");
    h.run_steps(4);
    assert_eq!(h.state().doc.path, Path::new(ISLE), "in the level");
    assert_eq!((whose(&h, "arch"), whose(&h, "gong")), (0, 1));
    assert_eq!(whose(&h, "empty"), 3);
    let mut unsaved = h.state().unsaved();
    unsaved.sort();
    assert_eq!(unsaved, [CAVES, ISLE, NORTH]);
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

/// A file that changes while the question of the edits kept is open: Recover
/// does not take it for one that did not, and says so first.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_file_that_changes_under_the_question_is_told_of() {
    let Some((h, tmp, repo)) = isle(WIDE) else {
        return;
    };
    drop(h);
    // SAFETY: --ignored --test-threads=1 only.
    unsafe { std::env::set_var("TRINO_EDITOR_SCENE", ISLE) };
    let mut h = crate::ui_tests_problems::start(WIDE);
    let bell = at(&h, "bell");
    h.state_mut().doc.scene.get_mut(&bell).unwrap().name = "gong".into();
    h.run_steps(3);
    h.state_mut().keep_unsaved();
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);

    let mut h = crate::ui_tests_problems::start(WIDE);
    let warned = |h: &Ui| {
        let mut texts = painted(h).into_iter();
        texts.any(|t| t.contains("The file has changed since"))
    };
    assert!(h.state().left.len() == 1 && !warned(&h));
    std::fs::write(NORTH, FILES[1].1.replace("bell", "chime")).unwrap();
    press(&mut h, Role::Button, "Recover");
    h.run_steps(3);
    assert!(h.state().left.len() == 1 && warned(&h), "it asks again");
    press(&mut h, Role::Button, "Recover");
    h.run_steps(4);
    assert!(h.state().left.is_empty());
    assert_eq!(whose(&h, "gong"), 1);
    save(&mut h);
    assert!(!h.state().doc.dirty(), "it was told what a save replaces");
    assert!(std::fs::read_to_string(NORTH).unwrap().contains("gong"));
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);
    drop(tmp);
    leave_temp_project(&repo);
}

/// What is drawn in the Scene view, by name.
fn drawn(h: &Ui) -> Vec<String> {
    let items = h.state().resolved.items.iter();
    let names = items
        .filter(|i| i.model.is_some())
        .map(|i| h.state().doc.scene.get(&i.owner).unwrap().name.clone());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

fn nudge(h: &mut Ui, name: &str) {
    let path = at(h, name);
    h.state_mut()
        .doc
        .scene
        .get_mut(&path)
        .unwrap()
        .transform
        .pos[1] += 1.0;
    h.run_steps(3);
}

fn undo(h: &mut Ui) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
}

fn said(h: &Ui, text: &str) -> bool {
    let mut lines = h.state().log.entries.iter();
    lines.any(|l| l.text.contains(text))
}

/// Every text on the screen.
fn painted(h: &Ui) -> Vec<String> {
    let shapes = h.output().shapes.iter();
    let texts = shapes.filter_map(|s| match &s.shape {
        egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
        _ => None,
    });
    texts.collect()
}

/// A file that broke under edits: the edits are back by an undo, no save goes
/// over the file, and the editor does not close with no word.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_file_that_broke_under_edits_is_asked_about() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    const MARKS: &str = "<<<<<<< ours\n(version: 11,";
    nudge(&mut h, "tower");
    std::fs::write(NORTH, MARKS).unwrap();
    wait_for(&mut h, "the news", |a| {
        let mut lines = a.log.entries.iter();
        lines.any(|l| l.text.contains("external change is invalid"))
    });
    run(&mut h, Cmd::Revert);
    assert!(row(&h, "File north") && !row(&h, "tower"));
    undo(&mut h);
    assert!(row(&h, "tower"));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.run_steps(4);
    assert!(said(&h, "nothing was saved") && h.state().doc.dirty());
    assert_eq!(std::fs::read_to_string(NORTH).unwrap(), MARKS);

    // In a tab behind another, closed: it asks, and Save says why it stays.
    run(&mut h, Cmd::OpenScene("scenes/showcase.scene.ron".into()));
    let i = h
        .state()
        .open_docs
        .iter()
        .position(|d| d.path == Path::new(ISLE));
    run(&mut h, Cmd::CloseScene(i.unwrap()));
    assert_eq!(h.state().closing, Some(crate::app::Leave::Tab));
    assert!(row(&h, NORTH), "it names the file");
    click(&mut h, "Save");
    assert!(h.state().closing.is_none());
    assert!(
        h.state()
            .open_docs
            .iter()
            .any(|d| d.path == Path::new(ISLE))
    );
    // Deleted, there is nothing to protect.
    std::fs::remove_file(NORTH).unwrap();
    run(&mut h, Cmd::OpenScene(ISLE.into()));
    save(&mut h);
    assert!(
        std::fs::read_to_string(NORTH)
            .unwrap()
            .contains("// The tower.")
    );

    // Gone and back with the text it had: news both times.
    let text = std::fs::read_to_string(NORTH).unwrap();
    std::fs::remove_file(NORTH).unwrap();
    wait_for(&mut h, "the file gone", |a| a.doc.dirty());
    std::fs::write(NORTH, text).unwrap();
    wait_for(&mut h, "the file back", |a| !a.doc.dirty());
    drop(h);
    leave_temp_project(&repo);
}

/// The question on closing works the texts of the files out once, and again
/// when something changed under it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_question_on_closing_reads_the_level_once() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let texts = || crate::level_files::WORKED_OUT.get();
    nudge(&mut h, "boat");
    let before = texts();
    h.run_steps(5);
    assert_eq!(texts(), before, "for no frame");
    h.state_mut().cmds.push(Cmd::Quit);
    h.run_steps(3);
    assert!(row(&h, SOUTH) && !row(&h, NORTH));
    // (The showcase is open behind it, with nothing to list.)
    assert_eq!(texts(), before + 1);
    h.run_steps(10);
    assert_eq!(texts(), before + 1, "once");
    std::fs::remove_file(NORTH).unwrap();
    wait_for(&mut h, "the news", |a| {
        let mut lines = a.log.entries.iter();
        lines.any(|l| l.text.contains("is not on disk any more"))
    });
    h.run_steps(2);
    assert!(row(&h, SOUTH) && row(&h, NORTH));
    click(&mut h, "Save");
    assert!(changed_on_disk() == [SOUTH] && h.state().closing.is_none());
    drop(h);
    leave_temp_project(&repo);
}

/// A new scene does not take the name of a part that has no file yet.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_name_an_open_level_has_is_taken() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    run(&mut h, Cmd::AddPart("caves".into()));
    run(&mut h, Cmd::CreateEmpty(false));
    for cmd in [
        Cmd::SaveSceneAs("caves".into()),
        Cmd::NewScene("caves".into()),
    ] {
        run(&mut h, cmd);
        assert_eq!(h.state().doc.path, Path::new(ISLE));
        assert_eq!(h.state().doc.scene.name, "isle");
        assert!(said(&h, "is a part of scenes/isle.scene.ron"));
        assert!(!Path::new(CAVES).exists());
    }
    save(&mut h);
    let caves = Scene::load(Path::new(CAVES)).unwrap();
    assert_eq!(caves.entities[0].name, "empty");
    // The dialog says what a copy of a level shares.
    run(
        &mut h,
        Cmd::Open(crate::dialogs::Dialog::save_scene_as("isle")),
    );
    let shares = |t: &String| t.contains("The two levels list the same parts");
    assert!(painted(&h).iter().any(shares));
    drop(h);
    leave_temp_project(&repo);
}

/// An entity that goes to a file put away goes out of the views and of the
/// selection with it, and an undo brings it back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_entity_goes_to_a_file_put_away() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    run(&mut h, Cmd::PutAway(0, true));
    // (One with something wrong, and one with nothing: a frame does less.)
    for (name, stays) in [("boat", "gate"), ("gate", "boat")] {
        let path = at(&h, name);
        run(&mut h, Cmd::Select(Some(path.clone())));
        run(&mut h, Cmd::MoveToFile(vec![path], 1));
        assert_eq!(whose(&h, name), 1);
        assert_eq!(drawn(&h), [stays]);
        assert!(h.state().doc.selection().is_empty());
        undo(&mut h);
        assert_eq!(drawn(&h), ["boat", "gate"]);
    }
    run(&mut h, Cmd::PutAway(0, false));
    assert_eq!(drawn(&h), ["boat", "gate", "tower"]);

    // "Move to root" leaves an entity in its file.
    h.get_by_label("bell").click_secondary();
    h.run_steps(3);
    press(&mut h, Role::Button, "Move to root");
    h.run_steps(3);
    assert_eq!((whose(&h, "bell"), at(&h, "bell").len()), (1, 1));
    assert_eq!(h.state().unsaved(), [NORTH]);
    drop(h);
    leave_temp_project(&repo);
}

/// What is wrong in a file put away is wrong still, and a click brings the file
/// back to show it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_problems_of_a_file_put_away_stay() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let rows = |h: &Ui| {
        let app = h.state();
        let mut all = app.problems(0..app.problems_count());
        all.retain(|r| r.message.contains("materials/no-such"));
        all
    };
    let before = rows(&h);
    assert_eq!(before.len(), 1);
    run(&mut h, Cmd::PutAway(1, true));
    assert_eq!(rows(&h), before);
    // An edit of what is in sight asks nothing of it.
    nudge(&mut h, "gate");
    assert_eq!(rows(&h), before);
    h.state_mut().check_files(vec![ISLE.into()]);
    wait_for(&mut h, "the check", |a| {
        !a.problems.running() && a.problems.checked.is_some()
    });
    assert_eq!(rows(&h).len(), 1, "{:#?}", rows(&h));
    let boat = at(&h, "boat");
    h.state_mut().go_to_problem(&before[0]);
    h.run_steps(4);
    assert_eq!(h.state().doc.sel.active(), Some(&boat));
    assert!(!h.state().doc.is_away(&boat) && drawn(&h).contains(&"boat".into()));
    // Mended while it is away (an undo, another program): gone.
    run(&mut h, Cmd::PutAway(1, true));
    std::fs::write(
        SOUTH,
        FILES[2].1.replace("materials/no-such", "materials/flat"),
    )
    .unwrap();
    let left = |a: &App| {
        let mut all = a.problems(0..a.problems_count()).into_iter();
        // (What the check said is of the file as it was.)
        all.any(|r| r.message.contains("materials/no-such") && r.levels.is_empty())
    };
    wait_for(&mut h, "the mended file", |a| !left(a));
    drop(h);
    leave_temp_project(&repo);
}

/// A part of two levels, right in one: what is wrong with it in the other is
/// said while the first is open, under the other's name.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_problem_of_another_level_is_said_in_this_one() {
    const HATCH: &str = "scenes/hatch.scene.ron";
    let Some((mut h, _tmp, repo)) = isle_with(WIDE, |project| {
        let hatch = r#"(version: 11, name: "hatch", entities: [(name: "hatch",
            model: Some((path: "models/crate")),
            props: Some((kind: "door", fields: [(key: "opens", value: Entity("yard/lever"))])))])"#;
        let bay = r#"(version: 17, name: "bay", parts: ["hatch"], entities: [
            (name: "yard", children: [(name: "lever", model: Some((path: "models/crate")))])])"#;
        let lake = r#"(version: 17, name: "lake", parts: ["hatch"], entities: [
            (name: "yard", model: Some((path: "models/crate")))])"#;
        for (name, text) in [("hatch", hatch), ("bay", bay), ("lake", lake)] {
            std::fs::write(project.join(format!("scenes/{name}.scene.ron")), text).unwrap();
        }
    }) else {
        return;
    };
    let files = ["scenes/bay.scene.ron", "scenes/lake.scene.ron"].map(Into::into);
    h.state_mut().check_files(files.to_vec());
    wait_for(&mut h, "the check", |a| {
        !a.problems.running() && a.problems.checked.is_some()
    });
    let rows = |h: &Ui| {
        let app = h.state();
        let mut all = app.problems(0..app.problems_count());
        all.retain(|r| r.message.contains("refers to `yard/lever`"));
        all
    };
    let lake = Path::new("scenes/lake.scene.ron");
    assert_eq!(rows(&h).len(), 1);
    assert_eq!(rows(&h)[0].levels, [lake]);
    run(&mut h, Cmd::OpenScene("scenes/bay.scene.ron".into()));
    run(&mut h, Cmd::FocusTab(Tab::Problems));
    assert_eq!(rows(&h).len(), 1, "it is not said by the open level");
    assert_eq!(rows(&h)[0].file.as_deref(), Some(Path::new(HATCH)));
    // The row has the level's name, and not the file's, which is open here.
    let line = painted(&h);
    let line = line.iter().find(|t| t.contains("refers to `yard/lever`"));
    let line = line.expect("the row");
    assert!(
        line.contains("(in the level scenes/lake.scene.ron)"),
        "{line}"
    );
    assert!(!line.contains(HATCH), "{line}");
    // In the other, the level says it itself: one row.
    run(&mut h, Cmd::OpenScene(lake.into()));
    assert_eq!(rows(&h).len(), 1);
    assert!(rows(&h)[0].levels.is_empty());
    // Put away, only the check knows what the yard has.
    run(&mut h, Cmd::PutAway(0, true));
    assert_eq!(rows(&h).len(), 1);
    assert_eq!(rows(&h)[0].levels, [lake]);
    drop(h);
    leave_temp_project(&repo);
}

/// The files of a level outside `scenes/` are followed, in folders of their
/// own too; and one that changed while it was off the list is said to have.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_folders_of_a_levels_files_are_followed() {
    const FAR: &str = "docs/far/north.scene.ron";
    #[cfg(unix)]
    const ROCKS: &str = "docs/shared/rocks.scene.ron";
    #[cfg(unix)]
    const ROCK: &str = r#"(version: 11, name: "rocks", entities: [(name: "rock")])"#;
    let Some((mut h, _tmp, repo)) = isle_with(WIDE, |project| {
        let own = r#"(version: 17, name: "far", parts: ["far/north"], entities: [])"#;
        std::fs::create_dir_all(project.join("docs/far")).unwrap();
        std::fs::write(project.join("docs/far.scene.ron"), own).unwrap();
        std::fs::write(project.join(FAR), FILES[1].1).unwrap();
        #[cfg(unix)]
        {
            let own = own.replace(r#""far/north""#, r#""far/north", "far/rocks""#);
            std::fs::write(project.join("docs/far.scene.ron"), own).unwrap();
            std::fs::create_dir(project.join("docs/shared")).unwrap();
            std::fs::write(project.join(ROCKS), ROCK).unwrap();
            let link = project.join("docs/far/rocks.scene.ron");
            std::os::unix::fs::symlink("../shared/rocks.scene.ron", link).unwrap();
        }
    }) else {
        return;
    };
    run(&mut h, Cmd::OpenScene("docs/far.scene.ron".into()));
    let has = |a: &App, name: &str| a.doc.scene.entities.iter().any(|e| e.name == name);
    assert!(has(h.state(), "tower"));
    std::fs::write(FAR, FILES[1].1.replace("tower", "beacon")).unwrap();
    wait_for(&mut h, "the part", |a| has(a, "beacon"));
    // One that is a link: the file it leads to.
    #[cfg(unix)]
    {
        std::fs::write(ROCKS, ROCK.replace("\"rock\"", "\"slab\"")).unwrap();
        wait_for(&mut h, "the file of the link", |a| has(a, "slab"));
    }

    run(&mut h, Cmd::RemovePart(0));
    std::fs::write(FAR, FILES[1].1.replace("tower", "mill")).unwrap();
    h.run_steps(3);
    undo(&mut h);
    assert!(has(h.state(), "beacon") && h.state().doc.dirty());
    assert!(said(&h, "while it was off the level"));
    run(&mut h, Cmd::Revert);
    assert!(has(h.state(), "mill") && !h.state().doc.dirty());
    drop(h);
    leave_temp_project(&repo);
}

/// A file with edits in two documents is written by one of them: Save All does
/// not write over what it has just written, and says which two.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn save_all_does_not_write_one_tab_over_another() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let height = || {
        let text = std::fs::read_to_string(NORTH).unwrap();
        let north = Scene::from_ron(&text).unwrap();
        north.entities[0].children[0].transform.pos[1]
    };
    nudge(&mut h, "bell");
    run(&mut h, Cmd::OpenScene(NORTH.into()));
    nudge(&mut h, "bell");
    nudge(&mut h, "bell");
    // The one in front goes first.
    let why = h.state_mut().save_all().unwrap_err();
    assert!(why.contains(ISLE) && why.contains(NORTH), "{why}");
    assert_eq!(height(), 2.0);
    assert!(h.state().any_dirty());
    // Asked again, the level's are written over those.
    h.run_steps(3);
    h.state_mut().save_all().unwrap();
    assert_eq!(height(), 1.0);
    drop(h);
    leave_temp_project(&repo);
}

/// A document that is refused holds back no other: the tab that has one of
/// its files writes it, and Save All says what stopped the level.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn save_all_writes_the_tab_when_the_level_is_refused() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    nudge(&mut h, "bell");
    nudge(&mut h, "gate");
    run(&mut h, Cmd::OpenScene(NORTH.into()));
    nudge(&mut h, "bell");
    nudge(&mut h, "bell");
    run(&mut h, Cmd::OpenScene(ISLE.into()));
    std::fs::write(ISLE, "<<<<<<< ours").unwrap();
    h.run_steps(3);
    let why = h.state_mut().save_all().unwrap_err();
    assert!(why.contains("until it is corrected"), "{why}");
    assert!(!why.contains("has edits in it"), "{why}");
    let text = std::fs::read_to_string(NORTH).unwrap();
    let north = Scene::from_ron(&text).unwrap();
    assert_eq!(north.entities[0].children[0].transform.pos[1], 2.0);
    drop(h);
    leave_temp_project(&repo);
}

/// A file deleted outside, open in a level and by itself with no edit: Save
/// All makes it again, once, and there is no error.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn save_all_makes_a_deleted_file_again_with_no_error() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    run(&mut h, Cmd::OpenScene(NORTH.into()));
    std::fs::remove_file(NORTH).unwrap();
    wait_for(&mut h, "the news", |a| {
        let mut lines = a.log.entries.iter();
        lines.any(|l| l.text.contains("is not on disk any more"))
    });
    h.run_steps(3);
    h.state_mut().save_all().unwrap();
    assert_eq!(std::fs::read_to_string(NORTH).unwrap(), FILES[1].1);
    assert!(!h.state().any_dirty());
    drop(h);
    leave_temp_project(&repo);
}

/// A save that ends in the middle says what it did write lost, and tells the
/// project's command of it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_save_that_stops_half_way_says_what_it_wrote() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let tower = at(&h, "tower");
    run(&mut h, Cmd::Select(Some(tower)));
    run(&mut h, Cmd::DeleteSelection);
    nudge(&mut h, "boat");
    let read_only = |on: bool| {
        let mut may = std::fs::metadata(SOUTH).unwrap().permissions();
        may.set_readonly(on);
        std::fs::set_permissions(SOUTH, may).unwrap();
    };
    read_only(true);
    if std::fs::OpenOptions::new().write(true).open(SOUTH).is_err() {
        h.state_mut().log.entries.clear();
        let why = h.state_mut().save_doc(crate::doc::Saving::Asked);
        let why = why.unwrap_err();
        assert!(why.contains("saved: north"), "{why}");
        assert!(said(&h, "comment not kept: // The tower."));
        assert_eq!(h.state().after_save.waiting(), [NORTH]);
    }
    read_only(false);
    drop(h);
    leave_temp_project(&repo);
}

/// The search does not find what is put away, and says how much that is, so
/// that nothing out of sight is selected and deleted.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_search_does_not_find_what_is_put_away() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    press(&mut h, Role::Button, "Put away north");
    // `o`: rope, boat and the tower, which is put away.
    h.state_mut().hierarchy_filter = "o".into();
    h.run_steps(3);
    assert!(row(&h, "2 found, 1 in files put away"));
    run(&mut h, Cmd::SelectMatching);
    let selected = h.state().doc.selection();
    let mut selected: Vec<_> = selected
        .iter()
        .map(|p| h.state().doc.scene.get(p).unwrap().name.clone())
        .collect();
    selected.sort();
    assert_eq!(selected, ["boat", "rope"]);
    h.state_mut().hierarchy_filter = "tower".into();
    run(&mut h, Cmd::Select(None));
    assert!(row(&h, "0 found, 1 in files put away"));
    assert!(row(&h, "Only in files put away"));
    assert!(!row(&h, "Select All Matching"));
    run(&mut h, Cmd::SelectMatching);
    assert!(h.state().doc.selection().is_empty());
    assert!(said(&h, "1 in files put away"));
    drop(h);
    leave_temp_project(&repo);
}

/// A file taken off the list leaves the others' rows closed or open as they
/// were.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_closed_file_stays_closed_when_one_before_it_leaves() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let south = crate::panels::hierarchy::file_row(2);
    h.state_mut().collapsed.insert(south);
    h.run_steps(3);
    assert!(row(&h, "tower") && !row(&h, "pier"));
    run(&mut h, Cmd::RemovePart(0));
    assert!(!row(&h, "File north"));
    assert!(
        row(&h, "File isle/south") && !row(&h, "pier"),
        "still closed"
    );
    assert!(row(&h, "gate"));
    undo(&mut h);
    assert!(row(&h, "tower") && !row(&h, "pier"));
    drop(h);
    leave_temp_project(&repo);
}

/// The view through a camera whose file is put away lets go of it, and says
/// that this is why.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_camera_put_away_is_said_to_be_put_away() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let tower = at(&h, "tower");
    let e = h.state_mut().doc.scene.get_mut(&tower).unwrap();
    e.camera = Some(trino_scene::CameraComponent::default());
    h.run_steps(3);
    run(&mut h, Cmd::LookThrough(Some((tower, 0))));
    assert!(h.state().scene_view.through().is_some());
    press(&mut h, Role::Button, "Put away north");
    h.run_steps(3);
    assert!(h.state().scene_view.through().is_none());
    assert!(said(&h, "through tower: its file is put away"));
    drop(h);
    leave_temp_project(&repo);
}

/// Play here goes without a part that did not open, and says which file that
/// is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_here_says_what_it_goes_without() {
    // (Opening it says an error, so not by `isle_with`.)
    let Some((mut h, _tmp, repo)) = temp_project_app_with(WIDE, |_, project| {
        write_isle(project);
        std::fs::write(project.join(NORTH), "<<<<<<< ours").unwrap();
        std::fs::write(
            project.join(SOUTH),
            r#"(version: 11, name: "south", entities: [])"#,
        )
        .unwrap();
    }) else {
        return;
    };
    run(&mut h, Cmd::OpenScene(ISLE.into()));
    run(&mut h, Cmd::PlayHere);
    assert!(h.state().game_view.play.is_some());
    assert!(said(&h, "Play here is without what scenes/north.scene.ron"));
    run(&mut h, Cmd::StopPlayHere);
    drop(h);
    leave_temp_project(&repo);
}

/// What is made of a part's root is of that part (the copies of Array), and
/// what is pasted at the root goes in the file picked.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn copies_are_of_the_file_they_are_made_in() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let files = |h: &Ui| {
        let roots = h.state().doc.scene.entities.iter();
        let boats = roots.filter(|e| e.name.starts_with("boat"));
        boats.map(|e| e.part).collect::<Vec<_>>()
    };
    let boat = at(&h, "boat");
    h.state_mut().doc.select_only(Some(boat));
    let step = [1.0, 0.0, 0.0];
    run(&mut h, Cmd::ArrayCopies { count: 2, step });
    assert_eq!(files(&h), [2, 2, 2]);
    undo(&mut h);
    assert_eq!(files(&h), [2]);

    let boat = at(&h, "boat");
    let app = h.state();
    let refs = app.doc.refs();
    let clip = trino_scene::clip::Clip::of(&app.doc.scene, &[boat], refs, &app.lib);
    h.state_mut().doc.select_only(None);
    run(&mut h, Cmd::ActiveFile(1));
    run(&mut h, Cmd::PasteEntities(Box::new(clip)));
    assert_eq!(files(&h), [2, 1]);
    undo(&mut h);
    assert_eq!(files(&h), [2]);
    drop(h);
    leave_temp_project(&repo);
}

/// The problems of a file put away are worked out again when the entity that
/// had one leaves it: it is said once, by the views that show it now.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_entity_that_leaves_a_file_put_away_is_said_once() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let rows = |h: &Ui| {
        let app = h.state();
        let all = app.problems(0..app.problems_count()).into_iter();
        all.filter(|r| r.message.contains("materials/no-such"))
            .count()
    };
    let boat = at(&h, "boat");
    run(&mut h, Cmd::MoveToFile(vec![boat], 0));
    // Back in south, which is then put away; and out of it again.
    undo(&mut h);
    run(&mut h, Cmd::PutAway(1, true));
    assert_eq!(rows(&h), 1);
    h.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::Z,
    );
    h.run_steps(4);
    assert!(drawn(&h).contains(&"boat".into()), "it left south");
    assert_eq!(rows(&h), 1);
    drop(h);
    leave_temp_project(&repo);
}

/// Dropped between two rows of another file, a root goes there, in that file,
/// and one undo brings it back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_root_dropped_between_rows_goes_in_their_file() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let files = |h: &Ui| ["gate", "tower", "boat"].map(|n| whose(h, n));
    let before = h.state().doc.scene.clone();
    let from = h.get_by_label("boat").rect().center();
    // The upper edge of the row of "tower", at the level of a root.
    let tower = h.get_by_label("tower").rect();
    let to = tower.min + egui::vec2(44.0, 2.0);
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
    assert_eq!(files(&h), [0, 1, 1]);
    let (boat, tower) = (at(&h, "boat"), at(&h, "tower"));
    assert_eq!((boat.len(), boat[0] + 1), (1, tower[0]));
    undo(&mut h);
    assert!(h.state().doc.scene == before);
    assert_eq!(files(&h), [0, 1, 2]);
    drop(h);
    leave_temp_project(&repo);
}

/// The isle with a `stand(post cap)` instance in north, which has `extra` added
/// under its root; its parts show.
fn isle_with_an_instance() -> Option<(Ui, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = isle_with(WIDE, |project| {
        let one = |name: &str| crate_at(name, [0.0, 0.0, 0.0]);
        let mut root = Entity::new("stand");
        root.children = vec![one("post"), one("cap")];
        let prefab = Prefab::new(root).to_ron();
        std::fs::write(project.join("prefabs/stand.prefab.ron"), prefab).unwrap();
        let mut instance = Entity::new("stand-1");
        let mut says = PrefabInstance::new("prefabs/stand");
        says.overrides = vec![Override {
            added: vec![one("extra")],
            ..Default::default()
        }];
        instance.prefab = Some(says);
        let mut north = Scene::new("north");
        let mut tower = one("tower");
        tower.children = vec![one("bell")];
        north.entities = vec![tower, instance];
        std::fs::write(project.join(NORTH), north.to_ron()).unwrap();
    })?;
    let instance = at(&h, "stand-1");
    h.state_mut().expanded.insert(instance);
    h.run_steps(2);
    Some((h, tmp, repo))
}

/// The rows of the two sorts of part, and the change each leaves in the
/// instance it goes out of.
const PARTS_OUT: [(&str, &str, &str); 2] = [
    ("cap, a part", "cap", "cap: removed"),
    ("extra, added here", "extra", ""),
];

/// `name` is a root of file `whose`, selected, and out of the instance, which
/// says `says` (`""`: nothing any more).
fn is_out(h: &Ui, name: &str, whose_file: usize, says: &str) {
    assert_eq!(at(h, name).len(), 1, "{name} is a root");
    assert_eq!(whose(h, name), whose_file, "{name}");
    assert!(h.state().doc.selection().contains(&at(h, name)), "{name}");
    let e = h.state().doc.scene.get(&at(h, "stand-1")).unwrap();
    let changes = e.prefab.as_ref().unwrap().changes();
    let changes: Vec<String> = changes.iter().map(|c| c.to_string()).collect();
    match says {
        "" => assert!(changes.is_empty(), "{changes:?}"),
        says => assert!(changes.iter().any(|c| c == says), "{changes:?}"),
    }
}

/// One undo is all of it.
fn undone(h: &mut Ui, before: &Scene) {
    undo(h);
    assert!(h.state().doc.scene == *before);
    assert!(!h.state().doc.can_undo(), "one step");
}

fn drag_row(h: &mut Ui, from: egui::Pos2, to: egui::Pos2) {
    drag(h, &[from, from.lerp(to, 0.5), to]);
}

/// A part of an instance dropped between the roots of any file goes out of the
/// instance and is a root there, as in a scene of one file.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_dropped_between_rows_is_a_root_of_that_file() {
    let Some((mut h, _tmp, repo)) = isle_with_an_instance() else {
        return;
    };
    let before = h.state().doc.scene.clone();
    // The upper edge of a row, at the level of a root.
    let edge = |h: &Ui, name: &str| h.get_by_label(name).rect().min + egui::vec2(44.0, 2.0);
    for (label, name, says) in PARTS_OUT {
        // "gate" is the first root, before the instance: 0 is still 0 with the
        // instance open.
        for (over, file) in [("gate", 0), ("boat", 2)] {
            let from = h.get_by_label(label).rect().center();
            let to = edge(&h, over);
            drag_row(&mut h, from, to);
            no_errors(&h);
            is_out(&h, name, file, says);
            assert_eq!(at(&h, name)[0] + 1, at(&h, over)[0], "before {over}");
            let unsaved = h.state().unsaved();
            assert!(unsaved.iter().any(|f| f == Path::new(NORTH)), "{unsaved:?}");
            undone(&mut h, &before);
        }

        // With the rest of the selection it is in, and another one active.
        let nth = if name == "cap" { 1 } else { 2 };
        let part = [&at(&h, "stand-1")[..], &[PARTS, nth]].concat();
        let gate = at(&h, "gate");
        run(&mut h, Cmd::Select(Some(part.clone())));
        run(&mut h, Cmd::ToggleSelect(gate.clone()));
        assert_eq!(h.state().doc.sel.active(), Some(&gate));
        let from = h.get_by_label(label).rect().center();
        let to = edge(&h, "boat");
        drag_row(&mut h, from, to);
        no_errors(&h);
        is_out(&h, name, 2, says);
        assert_eq!(whose(&h, "gate"), 2);
        assert_eq!(h.state().doc.selection().len(), 2);
        assert_eq!(h.state().doc.sel.active(), Some(&at(&h, "gate")));
        undone(&mut h, &before);
    }
    drop(h);
    leave_temp_project(&repo);
}

/// A part goes to another file by its row's menu, and by a drop on the file's
/// row; nothing to move is said.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_goes_to_a_file_by_its_menu_and_by_a_drop() {
    let Some((mut h, _tmp, repo)) = isle_with_an_instance() else {
        return;
    };
    let before = h.state().doc.scene.clone();
    for (label, name, says) in PARTS_OUT {
        h.get_by_label(label).click_secondary();
        h.run_steps(3);
        press(&mut h, Role::Button, "Move to file");
        press(&mut h, Role::Button, "isle/south");
        egui::Popup::close_all(&h.ctx);
        h.run_steps(3);
        no_errors(&h);
        is_out(&h, name, 2, says);
        undone(&mut h, &before);

        let from = h.get_by_label(label).rect().center();
        let to = h.get_by_label("File isle").rect().center();
        drag_row(&mut h, from, to);
        no_errors(&h);
        is_out(&h, name, 0, says);
        undone(&mut h, &before);
    }

    let gate = at(&h, "gate");
    run(&mut h, Cmd::Select(Some(gate.clone())));
    let in_file = Cmd::MoveInFile {
        paths: Vec::new(),
        at: 0,
        whose: 1,
    };
    for cmd in [
        Cmd::MoveToFile(Vec::new(), 1),
        Cmd::MoveToFile(vec![vec![99]], 1),
        in_file,
    ] {
        let from = h.state().log.entries.len();
        run(&mut h, cmd);
        let lines = h.state().log.entries.iter().skip(from);
        let lines: Vec<_> = lines.map(|l| l.text.as_str()).collect();
        assert!(
            lines.iter().any(|l| l.contains("nothing to move")),
            "{lines:?}"
        );
        assert!(h.state().doc.scene == before);
        assert_eq!(h.state().doc.selection(), std::slice::from_ref(&gate));
    }
    drop(h);
    leave_temp_project(&repo);
}

/// The rows of parts are a level under their instance, the removed ones too,
/// under the rows of the files.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_parts_of_an_instance_are_a_level_under_it() {
    let Some((mut h, _tmp, repo)) = isle_with_an_instance() else {
        return;
    };
    // Where the name of a row of the Hierarchy is written.
    let x = |h: &Ui, name: &str| {
        let mut shapes = h.output().shapes.iter();
        let written = shapes.find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == name && t.pos.x < 420.0 => Some(t.pos.x),
            _ => None,
        });
        written.unwrap_or_else(|| panic!("no row `{name}`"))
    };
    let level = x(&h, "stand-1") - x(&h, "gate");
    assert_eq!(level, 0.0, "both are roots");
    let step = x(&h, "bell") - x(&h, "tower");
    assert!(step > 0.0);
    // The prefab's root is under the instance, and the rest under that.
    assert_eq!(x(&h, "stand") - x(&h, "stand-1"), step);
    for part in ["post", "cap", "extra"] {
        assert_eq!(x(&h, part) - x(&h, "stand"), step, "{part}");
    }
    let cap = [&at(&h, "stand-1")[..], &[PARTS, 1]].concat();
    run(&mut h, Cmd::Select(Some(cap)));
    run(&mut h, Cmd::DeleteSelection);
    assert!(h.query_by_label("cap, removed here").is_some());
    assert_eq!(x(&h, "cap") - x(&h, "stand"), step, "removed");
    drop(h);
    leave_temp_project(&repo);
}

/// A part selected in a file that is put away is selected no more: Delete does
/// not reach what is out of sight.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_of_a_file_put_away_is_not_selected() {
    let Some((mut h, _tmp, repo)) = isle_with_an_instance() else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let instance = at(&h, "stand-1");
    let gate = at(&h, "gate");
    for nth in [1, 2] {
        let part = [&instance[..], &[PARTS, nth]].concat();
        run(&mut h, Cmd::SelectMany(vec![gate.clone(), part]));
        assert_eq!(h.state().doc.selection().len(), 2);
        run(&mut h, Cmd::PutAway(0, true));
        assert_eq!(h.state().doc.selection(), std::slice::from_ref(&gate));
        run(&mut h, Cmd::PutAway(0, false));
    }
    run(
        &mut h,
        Cmd::Select(Some([&instance[..], &[PARTS, 1]].concat())),
    );
    run(&mut h, Cmd::PutAway(0, true));
    h.key_press(egui::Key::Delete);
    h.run_steps(4);
    assert!(h.state().doc.scene == before);
    assert!(!h.state().doc.dirty());
    drop(h);
    leave_temp_project(&repo);
}

/// The row of the level's own file stays closed when a part leaves the level,
/// and when it comes back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_levels_own_file_stays_closed_when_a_part_leaves() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let own = crate::panels::hierarchy::file_row(0);
    h.state_mut().collapsed.insert(own);
    h.run_steps(3);
    assert!(!row(&h, "gate") && row(&h, "tower"));
    run(&mut h, Cmd::RemovePart(0));
    assert!(!row(&h, "File north"));
    assert!(row(&h, "File isle") && !row(&h, "gate"), "still closed");
    undo(&mut h);
    assert!(row(&h, "tower") && !row(&h, "gate"));
    drop(h);
    leave_temp_project(&repo);
}

/// What a save that ends in the middle did write is written by it: in the same
/// Save All the other tab of such a file does not go over it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
#[cfg(unix)]
fn save_all_does_not_write_over_a_save_that_stopped_half_way() {
    let Some((mut h, _tmp, repo)) = isle(WIDE) else {
        return;
    };
    let height = || {
        let text = std::fs::read_to_string(NORTH).unwrap();
        let north = Scene::from_ron(&text).unwrap();
        north.entities[0].children[0].transform.pos[1]
    };
    nudge(&mut h, "bell");
    nudge(&mut h, "boat");
    run(&mut h, Cmd::OpenScene(NORTH.into()));
    nudge(&mut h, "bell");
    nudge(&mut h, "bell");
    run(&mut h, Cmd::OpenScene(ISLE.into()));
    let read_only = |on: bool| {
        let mut may = std::fs::metadata(SOUTH).unwrap().permissions();
        may.set_readonly(on);
        std::fs::set_permissions(SOUTH, may).unwrap();
    };
    read_only(true);
    // (Nothing is read-only for root.)
    if std::fs::OpenOptions::new().write(true).open(SOUTH).is_err() {
        h.state_mut().log.entries.clear();
        let why = h.state_mut().save_all().unwrap_err();
        h.run_steps(2);
        assert_eq!(height(), 1.0, "the level's: {why}");
        assert!(
            said(&h, "has edits in it") || why.contains("has edits in it"),
            "{why}"
        );
    }
    read_only(false);
    drop(h);
    leave_temp_project(&repo);
}
