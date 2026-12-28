//! The editor on a scene of thousands of entities (issue #329). `#[ignore]`d
//! and run like [`crate::ui_tests`]; the times are in
//! [`crate::large_scene`].

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::{App, Cmd};
use crate::large_scene::{LARGE, editor, probe};
use crate::ui_tests::{click, leave_temp_project};

/// The Hierarchy of a large scene lays out the rows in sight: it opens at the
/// top, goes to what is selected wherever it is, and by the wheel; a row
/// clicked is the one it says.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_long_hierarchy_goes_to_its_rows() {
    let Some((mut h, _tmp, repo)) = editor(2_000) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(8);
    let row = |h: &Harness<'static, App>, name: &str| h.query_by_label(name).map(|n| n.rect());
    let first = row(&h, "group-000").expect("the first row");
    assert!(row(&h, "part-01996").is_none(), "a row out of sight");

    let path = probe(&h.state().doc.scene);
    h.state_mut().cmds.push(Cmd::Select(Some(path)));
    h.run_steps(20);
    assert!(row(&h, "group-000").is_none());
    let shown = row(&h, crate::large_scene::PROBE).expect("the selected row");
    assert!(shown.top() > first.top() - 1.0 && shown.bottom() < 1_000.0);
    // The one above it, five rows up, whose place in the list is known.
    let above = row(&h, "part-01993").expect("a row near it");
    assert!((shown.center().y - above.center().y - 5.0 * 24.0).abs() < 5.0 * 8.0);
    click(&mut h, "part-01993");
    h.run_steps(3);
    let doc = &h.state().doc;
    let selected = doc.scene.get(doc.selected.as_ref().unwrap()).unwrap();
    assert_eq!(selected.name, "part-01993");

    h.hover_at(above.center());
    for _ in 0..60 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 2_000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(30);
    assert_eq!(row(&h, "group-000"), Some(first));
    drop(h);
    leave_temp_project(&repo);
}

/// The names a reference field offers follow the scene: one renamed, one
/// new, one gone.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_reference_offers_the_entities_there_are() {
    let Some((mut h, _tmp, repo)) = editor(500) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    let path = probe(&h.state().doc.scene);
    h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
    h.run_steps(3);
    let offers = |h: &mut Harness<'static, App>, name: &str| {
        h.run_steps(3);
        let names = h.state_mut().entity_choices();
        h.state_mut().keep_entity_choices(names.clone());
        names.iter().any(|n| n.ends_with(name))
    };
    assert!(offers(&mut h, "/probe") && !offers(&mut h, "/scout"));
    let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
    e.name = "scout".into();
    assert!(offers(&mut h, "/scout") && !offers(&mut h, "/probe"));
    h.state_mut().cmds.push(Cmd::Undo);
    assert!(offers(&mut h, "/probe") && !offers(&mut h, "/scout"));
    h.state_mut().cmds.push(Cmd::Delete(path));
    assert!(!offers(&mut h, "/probe"));
    let new = trino_scene::Entity::new("lookout");
    h.state_mut().doc.scene.entities.push(new);
    assert!(offers(&mut h, "lookout"));
    drop(h);
    leave_temp_project(&repo);
}
