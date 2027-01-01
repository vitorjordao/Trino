//! Headless flows of issue #335: the Problems tab, the project's tag list
//! and the recovery of unsaved edits, `#[ignore]`d and run like
//! [`crate::ui_tests`].

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::{App, Cmd, Tab};
use crate::ui_tests::{
    click, find, leave_temp_project, press, temp_project_app, temp_project_app_with, wait_for,
};

type Ui = Harness<'static, App>;

fn tab(h: &mut Ui, tab: Tab) {
    h.state_mut().cmds.push(Cmd::FocusTab(tab));
    h.run_steps(3);
}

fn all(h: &Ui) -> Vec<crate::panels::problems::Row> {
    h.state().problems(0..h.state().problems_count())
}

/// A second scene, with a mistake in a child of a closed group, and a tag
/// list the showcase keeps to but for one tag.
const YARD: &str = r#"(version: 11, name: "yard", entities: [
    (name: "shed", children: [
        (name: "tools"),
        (name: "rake", model: Some((path: "models/crate", material: Some("materials/no-such")))),
    ]),
])"#;

fn tags_of_showcase(project: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(project.join("scenes/showcase.scene.ron")).unwrap();
    let scene = trino_scene::Scene::from_ron(&text).unwrap();
    let mut tags = Vec::new();
    scene.walk(|_, e| tags.extend(e.tags.iter().cloned()));
    for file in std::fs::read_dir(project.join("prefabs"))
        .unwrap()
        .flatten()
    {
        if let Ok(p) = trino_scene::Prefab::load(&file.path()) {
            let mut one = trino_scene::Scene::new("");
            one.entities.push(p.root);
            one.walk(|_, e| tags.extend(e.tags.iter().cloned()));
        }
    }
    tags.sort();
    tags.dedup();
    tags
}

fn write_tags(project: &std::path::Path, tags: &[String]) {
    let rows = tags
        .iter()
        .map(|t| format!("(name: {t:?}, help: \"What {t} is\")"));
    let text = format!(
        "(version: 1, tags: [{}])",
        rows.collect::<Vec<_>>().join(", ")
    );
    std::fs::write(project.join("assets/tags.ron"), text).unwrap();
}

/// A problem of the open scene comes with the edit that makes it, a click
/// selects the entity and frames it, and it goes with the edit that mends
/// it. One in another scene opens that scene first.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_click_on_a_problem_leads_to_its_entity() {
    let Some((mut h, _tmp, repo)) =
        temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, project| {
            std::fs::write(project.join("scenes/yard.scene.ron"), YARD).unwrap();
            std::fs::create_dir_all(project.join("scenes/world")).unwrap();
            let deep = YARD.replace("materials/no-such", "materials/deep");
            std::fs::write(project.join("scenes/world/w.scene.ron"), deep).unwrap();
        })
    else {
        return;
    };
    tab(&mut h, Tab::Problems);
    let before = h.state().problems_count();
    let crate_ = find(&h.state().doc.scene, "loose-crate");
    let app = h.state_mut();
    let e = app.doc.scene.get_mut(&crate_).unwrap();
    let model = e.model.as_mut().unwrap();
    let good = model.material.replace("materials/gone".into());
    app.cmds.push(Cmd::Select(None));
    h.run_steps(3);
    assert_eq!(h.state().problems_count(), before + 1);

    h.state_mut().scene_view.cam.target = trino_core::Vec3::new(500.0, 0.0, 500.0);
    // (The row, with its icon: the Console has the message too.)
    click(&mut h, "  loose-crate: unknown material `materials/gone`");
    h.run_steps(3);
    assert_eq!(h.state().doc.sel.active(), Some(&crate_));
    let at = crate::ops::world_position(&h.state().doc.scene, &crate_).unwrap();
    let to = h.state().scene_view.cam.target;
    let d = at - to;
    assert!(d.dot(d) < 9.0, "framed: {at:?} {to:?}");

    let e = h.state_mut().doc.scene.get_mut(&crate_).unwrap();
    e.model.as_mut().unwrap().material = good;
    h.run_steps(3);
    assert_eq!(h.state().problems_count(), before, "mended, and gone");

    // The whole project, subfolders too: the other scene's mistake, in a row
    // that names it.
    press(&mut h, egui::accesskit::Role::Button, "Check all scenes");
    wait_for(&mut h, "the check", |a| {
        !a.problems.running() && a.problems.checked.is_some()
    });
    let deep = all(&h);
    let deep = deep.iter().find(|r| r.message.contains("materials/deep"));
    let deep = deep.and_then(|r| r.file.clone());
    assert_eq!(deep, Some("scenes/world/w.scene.ron".into()));
    click(&mut h, "unknown material `materials/no-such`");
    h.run_steps(6);
    let app = h.state();
    assert_eq!(app.doc.path, std::path::Path::new("scenes/yard.scene.ron"));
    assert_eq!(app.doc.sel.active(), Some(&vec![0, 1]));
    // (The document says it now, and the check's copy of it is not a second
    // row.)
    let rows = all(&h);
    let same = rows
        .iter()
        .filter(|r| r.message.contains("materials/no-such"));
    assert_eq!(same.count(), 1, "{rows:#?}");
    // It moved since it was checked: found by its name.
    let row = all(&h)
        .into_iter()
        .find(|r| r.message.contains("materials/no-such"))
        .unwrap();
    let app = h.state_mut();
    app.doc.scene.entities[0].children.swap(0, 1);
    app.doc.select_only(None);
    app.go_to_problem(&row);
    h.run_steps(3);
    assert_eq!(h.state().doc.sel.active(), Some(&vec![0, 0]));
    drop(h);
    leave_temp_project(&repo);
}

/// With `assets/tags.ron` the Inspector offers its names, marks one it has
/// not, and a save lists it among the problems; without the file a tag is
/// typed as before.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_projects_tags_are_offered_and_a_typo_is_a_problem() {
    let Some((mut h, tmp, repo)) =
        temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, project| {
            let mut tags = tags_of_showcase(project);
            tags.push("treasure".into());
            write_tags(project, &tags);
        })
    else {
        return;
    };
    let crate_ = find(&h.state().doc.scene, "loose-crate");
    let tags = |h: &Ui| h.state().doc.scene.get(&crate_).unwrap().tags.clone();
    let had = tags(&h);
    h.state_mut().cmds.push(Cmd::Select(Some(crate_.clone())));
    tab(&mut h, Tab::Inspector);
    press(&mut h, egui::accesskit::Role::Button, "+ tag");
    press(&mut h, egui::accesskit::Role::Button, "treasure");
    let mut want = had.clone();
    want.push("treasure".into());
    assert_eq!(tags(&h), want);
    // One undo step.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    assert_eq!(tags(&h), had);

    // A typo, from a file or an older scene.
    let app = h.state_mut();
    let e = app.doc.scene.get_mut(&crate_).unwrap();
    e.tags.push("tresure".into());
    app.save_doc(crate::doc::Saving::Asked).unwrap();
    wait_for(&mut h, "the check of the save", |a| {
        !a.problems.running() && a.problems.checked.is_some()
    });
    let rows = all(&h);
    let typo = rows.iter().find(|r| r.message.contains("`tresure`"));
    let typo = typo.unwrap_or_else(|| panic!("{rows:#?}"));
    assert!(
        typo.message.contains("did you mean `treasure`?"),
        "{typo:?}"
    );
    assert_eq!(typo.entity, Some(crate_.clone()));

    // The list goes: any text is a tag again.
    std::fs::remove_file(tmp.path().join("assets/tags.ron")).unwrap();
    wait_for(&mut h, "the list to go", |a| a.lib.tags.is_none());
    assert!(
        h.query_by_role_and_label(egui::accesskit::Role::Button, "+ tag")
            .is_none()
    );
    drop(h);
    leave_temp_project(&repo);
}

/// An editor dies with edits in two scenes: the next one offers both,
/// brings them back unsaved, and a save ends it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_dead_editor_offers_the_unsaved_scene_on_the_next_start() {
    let size = egui::vec2(1600.0, 1000.0);
    let Some((h, tmp, repo)) = temp_project_app_with(size, |_, project| {
        std::fs::write(project.join("scenes/yard.scene.ron"), YARD).unwrap();
    }) else {
        return;
    };
    drop(h);
    let start = || start(size);
    let mut h = start();
    let showcase = std::path::Path::new("scenes/showcase.scene.ron");
    let yard = std::path::Path::new("scenes/yard.scene.ron");
    let on_disk = std::fs::read_to_string(showcase).unwrap();
    let crate_ = find(&h.state().doc.scene, "loose-crate");
    let x = |h: &Ui, at: &[usize]| h.state().doc.scene.get(at).unwrap().transform.pos[0];
    let was = x(&h, &crate_);
    let edit = |h: &mut Ui, at: &[usize]| {
        h.state_mut().doc.scene.get_mut(at).unwrap().transform.pos[0] += 3.0;
        h.run_steps(3);
    };
    assert!(h.state().left.is_empty());
    edit(&mut h, &crate_);
    h.state_mut().cmds.push(Cmd::OpenScene(yard.into()));
    h.run_steps(3);
    edit(&mut h, &[0]);
    h.state_mut().keep_unsaved();
    h.state().autosave.as_ref().unwrap().wait();
    // Dropped, not closed: `on_exit` never runs.
    drop(h);

    let mut h = start();
    let mut left: Vec<_> = h.state().left.iter().map(|l| l.path.clone()).collect();
    left.sort();
    assert_eq!(left, [showcase, yard]);
    let session = h.state().left[0].session.clone();
    // "Ask me later" keeps them for the next start.
    press(&mut h, egui::accesskit::Role::Button, "Ask me later");
    assert!(h.state().left.is_empty() && session.exists());
    assert_eq!(x(&h, &crate_), was, "nothing brought back yet");
    drop(h);

    let mut h = start();
    assert_eq!(h.state().left.len(), 2);
    press(&mut h, egui::accesskit::Role::Button, "Recover");
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("Recover unsaved changes?")
            .is_none()
    );
    let mut unsaved = h.state().unsaved();
    unsaved.sort();
    assert_eq!(
        unsaved,
        ["scenes/showcase.scene.ron", "scenes/yard.scene.ron"]
    );
    h.state_mut().cmds.push(Cmd::OpenScene(yard.into()));
    h.run_steps(3);
    assert_eq!(x(&h, &[0]), 3.0);
    h.state_mut().cmds.push(Cmd::OpenScene(showcase.into()));
    h.run_steps(3);
    assert_eq!(x(&h, &crate_), was + 3.0);
    assert_eq!(
        std::fs::read_to_string(showcase).unwrap(),
        on_disk,
        "unsaved"
    );
    // The old folder went only after this session kept its own copy.
    h.state().autosave.as_ref().unwrap().wait();
    assert!(!session.exists());
    // Undo takes the recovery back, redo brings it again.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    assert_eq!(x(&h, &crate_), was);
    assert!(h.state_mut().doc.redo());
    h.state_mut().save_all().unwrap();
    h.run_steps(3);
    assert_ne!(std::fs::read_to_string(showcase).unwrap(), on_disk);
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);

    let h = start();
    assert!(h.state().left.is_empty(), "all of it was saved");
    drop(h);
    drop(tmp);
    leave_temp_project(&repo);
}

/// A scripted run leaves nothing in the project; an editor that ends with
/// nobody asked leaves its edits; one closed by a person who said "Don't
/// Save" throws them away.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scripted_or_closed_editor_leaves_no_copy() {
    let size = egui::vec2(1600.0, 1000.0);
    let Some((h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    assert!(h.state().autosave.is_none());
    let dir = std::path::Path::new(crate::autosave::DIR);
    assert!(!dir.exists());
    drop(h);
    let start = || start(size);
    let kept = || std::fs::read_dir(dir).unwrap().count();
    let mut h = start();
    h.state_mut().doc.scene.entities[0].transform.pos[0] += 1.0;
    // (Not kept yet: the end of the window does it.)
    eframe::App::on_exit(h.state_mut());
    // (Whole at once: the process may end here.)
    let left = crate::autosave::left_behind(std::path::Path::new("."));
    assert_eq!((left.len(), kept()), (1, 1));
    drop(h);

    let mut h = start();
    assert_eq!(h.state().left.len(), 1);
    // The question is the only thing that takes a key, or a paste.
    let entities = h.state().doc.scene.entities.len();
    h.state_mut().doc.select_only(Some(vec![0]));
    h.key_press(egui::Key::Delete);
    h.run_steps(3);
    h.event(egui::Event::Paste("(name: \"pasted\")".into()));
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.entities.len(), entities);
    press(&mut h, egui::accesskit::Role::Button, "Discard");
    h.state().autosave.as_ref().unwrap().wait();
    assert_eq!(kept(), 1, "this editor's own");
    h.key_press(egui::Key::Delete);
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.entities.len(), entities - 1);
    h.event(egui::Event::Paste("(name: \"pasted\")".into()));
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.entities.len(), entities);
    h.state_mut().cmds.push(Cmd::Quit);
    h.run_steps(3);
    press(&mut h, egui::accesskit::Role::Button, "Don't Save");
    eframe::App::on_exit(h.state_mut());
    assert_eq!(kept(), 0);
    drop(h);
    leave_temp_project(&repo);
}

/// An editor that keeps its edits (a test's is a scripted one, which does
/// not).
pub(crate) fn start(size: egui::Vec2) -> Ui {
    start_every(size, "0.01")
}

fn start_every(size: egui::Vec2, seconds: &str) -> Ui {
    // SAFETY: --ignored --test-threads=1 only (module docs).
    unsafe { std::env::set_var("TRINO_EDITOR_AUTOSAVE", seconds) };
    let mut h = Harness::builder()
        .with_size(size)
        .with_step_dt(0.25)
        .wgpu()
        .build_eframe(|cc| App::new(cc));
    unsafe { std::env::remove_var("TRINO_EDITOR_AUTOSAVE") };
    h.run_steps(4);
    h
}

/// Two dead editors, each with another prefab: recovering writes neither
/// file, one comes back and the other waits for the next start. And with
/// many files the buttons stay in a small window.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn recovering_writes_no_file() {
    use crate::autosave::Autosave;
    use crate::doc::Doc;
    let size = egui::vec2(960.0, 600.0);
    let Some((h, tmp, repo)) = temp_project_app(size) else {
        return;
    };
    drop(h);
    let root = tmp.path();
    let file = |name: &str| std::path::PathBuf::from(format!("prefabs/{name}.prefab.ron"));
    let text = |name: &str| std::fs::read_to_string(root.join(file(name))).unwrap();
    let leave = |docs: Vec<Doc>| {
        let mut a = Autosave::start(root, std::time::Duration::from_secs(60)).unwrap();
        a.look(docs.iter());
        a.leave();
    };
    let edited = |name: &str| {
        let prefab = trino_scene::Prefab::load(&root.join(file(name))).unwrap();
        let mut d = Doc::prefab(format!("prefabs/{name}"), file(name), &prefab, text(name));
        d.scene.entities[0].tags.push("recovered".into());
        d
    };
    let mut many = vec![edited("lamp")];
    // Scenes that were never saved.
    let fresh = |i: usize, x: f32| {
        let path = format!("scenes/new-{i}.scene.ron").into();
        let mut d = Doc::scene(path, trino_scene::Scene::new("new"), String::new());
        let crate_ = trino_scene::Entity::new("crate").at([x, 0.0, 0.0]);
        d.scene.entities.push(crate_);
        d
    };
    many.extend((0..40).map(|i| fresh(i, 1.0)));
    leave(many);
    // (The time of an edit is in seconds.)
    std::thread::sleep(std::time::Duration::from_millis(1100));
    leave(vec![edited("tree"), fresh(0, 2.0)]);
    // Somebody changed the first one since.
    let lamp = format!("// newer\n{}", text("lamp"));
    std::fs::write(root.join(file("lamp")), &lamp).unwrap();
    let tree = text("tree");

    let mut h = start(size);
    assert_eq!(h.state().left.len(), 43);
    let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Recover");
    let at = button.rect();
    assert!(at.min.y > 0.0 && at.max.y <= size.y, "{at:?}");
    crate::layout_audit::assert_clean(&mut h, size, true, "recover question");
    press(&mut h, egui::accesskit::Role::Button, "Recover");
    h.run_steps(4);
    h.state().autosave.as_ref().unwrap().wait();
    assert_eq!((text("lamp"), text("tree")), (lamp, tree), "nobody saved");
    let app = h.state();
    assert_eq!(app.doc.path, file("tree"));
    assert!(app.doc.dirty());
    // One tab a file, with the newest edits where both had left some.
    assert_eq!(app.unsaved().len(), 41);
    let first = std::path::Path::new("scenes/new-0.scene.ron");
    let scenes = app.parked.iter().chain(&app.open_docs);
    let mut twice = scenes.filter(|d| d.path == first);
    let x = twice.next().map(|d| d.scene.entities[0].transform.pos[0]);
    assert_eq!((x, twice.count()), (Some(2.0), 0));
    let waiting = crate::autosave::left_behind(root);
    let waiting: Vec<_> = waiting.iter().map(|l| l.path.clone()).collect();
    assert_eq!(waiting, [file("lamp")], "for the next start");
    drop(h);

    // A prefab whose file is gone can not come back, and does not stand in
    // the way of the other.
    std::fs::remove_file(root.join(file("tree"))).unwrap();
    let mut h = start(size);
    let left: Vec<_> = h.state().left.iter().map(|l| l.path.clone()).collect();
    assert!(left.contains(&file("tree")) && left.contains(&file("lamp")));
    press(&mut h, egui::accesskit::Role::Button, "Recover");
    h.run_steps(4);
    h.state().autosave.as_ref().unwrap().wait();
    assert_eq!(h.state().doc.path, file("lamp"));
    let waiting = crate::autosave::left_behind(root);
    let waiting: Vec<_> = waiting.iter().map(|l| l.path.clone()).collect();
    assert_eq!(waiting, [file("tree")], "for a hand to look at");
    drop(h);
    leave_temp_project(&repo);
}

/// What the frames may stop after: the window losing the keyboard with a
/// value still in a field, and a background tab closed with "Don't Save".
/// Nothing here waits for a round.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_copy_does_not_wait_for_a_round() {
    let size = egui::vec2(1600.0, 1000.0);
    let Some((h, tmp, repo)) = temp_project_app_with(size, |_, project| {
        std::fs::write(project.join("scenes/yard.scene.ron"), YARD).unwrap();
    }) else {
        return;
    };
    drop(h);
    let mut h = start_every(size, "10000");
    // What this editor would leave: its index, read past its own lock.
    let kept = |h: &Ui| {
        h.state().autosave.as_ref().unwrap().wait();
        let sessions = std::fs::read_dir(tmp.path().join(crate::autosave::DIR)).unwrap();
        let index = |s: std::fs::DirEntry| std::fs::read_to_string(s.path().join("index.ron"));
        let index = sessions.flatten().find_map(|s| index(s).ok());
        index.unwrap_or_default()
    };
    // In the hand: a field has the keyboard.
    let field = egui::Id::new("a field");
    h.state_mut().doc.scene.entities[0].transform.pos[0] += 1.0;
    for _ in 0..2 {
        h.ctx.memory_mut(|m| m.request_focus(field));
        h.run_steps(1);
    }
    assert_eq!(kept(&h), "");
    h.ctx.memory_mut(|m| m.request_focus(field));
    h.event(egui::Event::WindowFocused(false));
    h.run_steps(1);
    assert!(kept(&h).contains("showcase"));

    h.event(egui::Event::WindowFocused(true));
    h.run_steps(3);
    h.state_mut()
        .cmds
        .push(Cmd::OpenScene("scenes/yard.scene.ron".into()));
    h.run_steps(3);
    assert!(kept(&h).contains("showcase"));
    h.state_mut().cmds.push(Cmd::CloseScene(0));
    h.run_steps(3);
    press(&mut h, egui::accesskit::Role::Button, "Don't Save");
    assert!(h.state().open_docs.is_empty());
    assert_eq!(kept(&h), "", "dropped, and not offered");
    drop(h);
    leave_temp_project(&repo);
}

/// A portal name that fits two cells is a note, not a warning: the status
/// bar counts it like the Problems tab does (issue #360).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_status_bar_counts_notes_with_the_warnings() {
    const AMBIGUOUS: &str = r#"(version: 18, name: "two halls", entities: [
        (name: "east", children: [(name: "hall", vis: Some(Cell(size: (4, 4, 4))))]),
        (name: "west", transform: (pos: (8, 0, 0), rot: (0, 0, 0), scale: (1, 1, 1)), children: [
            (name: "hall", vis: Some(Cell(size: (4, 4, 4)))),
        ]),
        (name: "yard", transform: (pos: (4, 0, 0), rot: (0, 0, 0), scale: (1, 1, 1)),
         vis: Some(Cell(size: (4, 4, 4)))),
        (name: "door", vis: Some(Portal(size: (1, 2, 1), a: "hall", b: "yard"))),
    ])"#;
    let Some((h, _tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, project| {
        std::fs::write(project.join("scenes/showcase.scene.ron"), AMBIGUOUS).unwrap();
    }) else {
        return;
    };
    assert_eq!(h.state().problems_count(), 1);
    assert!(h.query_by_label_contains("1 scene issue(s)").is_some());
    leave_temp_project(&repo);
}

/// GameObject › Wrap Selection in a Cell (issue #377): a room around what is
/// selected, which stays where it was.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_selection_is_wrapped_in_a_cell() {
    let Some((mut h, _tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, _| {})
    else {
        return;
    };
    let path = find(&h.state().doc.scene, "loose-crate");
    let at = h.state().doc.scene.get(&path).unwrap().transform.pos;
    h.state_mut().cmds.push(Cmd::Select(Some(path)));
    h.state_mut().cmds.push(Cmd::WrapInCell);
    h.run_steps(3);
    let crate_path = find(&h.state().doc.scene, "loose-crate");
    let (cell, own) = crate_path.split_at(crate_path.len() - 1);
    let room = h.state().doc.scene.get(cell).expect("a room over it");
    assert!(matches!(
        room.vis,
        Some(trino_scene::VisComponent::Cell { .. })
    ));
    assert_eq!(own, [0]);
    let local = h.state().doc.scene.get(&crate_path).unwrap().transform.pos;
    for i in 0..3 {
        assert!((room.transform.pos[i] + local[i] - at[i]).abs() < 1e-4);
    }
    // The Inspector shows the new cell: its rows, and why it is drawn.
    let size = egui::vec2(1600.0, 1000.0);
    crate::layout_audit::assert_clean(&mut h, size, true, "a cell in the Inspector");
    leave_temp_project(&repo);
}

/// Under a turned parent the new room keeps its children where they were, and
/// one Undo takes the whole wrap back (issue #377).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_wrap_under_a_turned_parent_keeps_places_and_undoes_at_once() {
    const TURNED: &str = r#"(version: 18, name: "t", entities: [
        (name: "house", transform: (pos: (2, 0, 1), rot: (0, 30, 0), scale: (1, 1, 1)),
         children: [
            (name: "box", transform: (pos: (1, 0, 0), rot: (0, 0, 0), scale: (1, 1, 1)),
             model: Some((path: "models/crate"))),
        ]),
    ])"#;
    let Some((mut h, _tmp, repo)) =
        temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, project| {
            std::fs::write(project.join("scenes/showcase.scene.ron"), TURNED).unwrap();
        })
    else {
        return;
    };
    let world = |h: &Ui| {
        let items = &h.state().resolved.items;
        let item = items.iter().find(|i| i.name.ends_with("box")).unwrap();
        item.matrix.transform_point(trino_core::Vec3::ZERO)
    };
    let (before, text) = (world(&h), h.state().doc.scene.to_ron());
    h.state_mut().cmds.push(Cmd::Select(Some(vec![0, 0])));
    h.state_mut().cmds.push(Cmd::WrapInCell);
    h.run_steps(3);
    assert_eq!(find(&h.state().doc.scene, "box"), [0, 0, 0]);
    let moved = world(&h) - before;
    assert!(moved.dot(moved) < 1e-6, "{moved:?}");
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.to_ron(), text);
    leave_temp_project(&repo);
}
