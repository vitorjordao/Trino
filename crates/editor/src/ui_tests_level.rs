//! A whole level from the editor alone (issue #340): made from an empty scene
//! with menus, dialogs, keys and fields, then edited, saved, checked and
//! played. The page `docs/EDITING_LEVELS.md` walks through the same flow.
//! Nothing here writes to the document: every change is a click, a key or a
//! typed value. `#[ignore]`d and run like [`crate::ui_tests`].

use crate::app::App;
use crate::ui_tests::{
    click, find, leave_temp_project, set_value, temp_project_app_timed, wait_for,
};
use eframe::egui::{self, Key, Modifiers};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use trino_scene::{Entity, PropValue, Scene};

type H = Harness<'static, App>;

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "gate", fields: [
        (key: "opens", default: Entity("")),
        (key: "seconds", default: F32(1.5), min: 0.1, max: 10.0, unit: "s"),
    ]),
    (kind: "guard", fields: [
        (key: "sight", default: F32(6.0), min: 0.5, max: 20.0, unit: "m"),
    ]),
    (kind: "loot", fields: [(key: "coins", default: I32(3), min: 0.0, max: 99.0)]),
    (kind: "sign", fields: [(key: "text", default: Text("keep out"))]),
])"#;

/// Rows, cells in a row and parts in a cell: 20 x (1 + 100 x 5) entities.
const ROWS: usize = 20;
const CELLS: usize = 100;
const PARTS: [&str; 4] = ["door", "keeper", "chest", "board"];
/// The blocks a part has: the first one, two, three or all four of these.
const KINDS: [&str; 4] = ["gate", "guard", "loot", "sign"];
/// And the entity every new scene starts with.
const ALL: usize = ROWS * (1 + CELLS * (1 + PARTS.len())) + 1;

fn count(scene: &Scene) -> usize {
    let mut n = 0;
    scene.walk(|_, _| n += 1);
    n
}

fn type_over(h: &mut H, text: &str) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
}

/// A menu's way down to its item (the shortest of the labels that have its
/// name: "Create Empty" is also the start of "Create Empty Child").
fn menu(h: &mut H, way: &[&str], item: &str) {
    for name in way {
        click(h, name);
    }
    let items = h.query_all_by_label_contains(item);
    let it = items.min_by_key(|n| n.accesskit_node().label().map_or(0, |l| l.len()));
    it.unwrap_or_else(|| panic!("{way:?} › {item}")).click();
    h.run_steps(3);
    egui::Popup::close_all(&h.ctx);
    h.run_steps(3);
}

/// GameObject › `item`, then its name: F2, the text, Enter.
fn create(h: &mut H, item: &str, name: &str) {
    let before = count(&h.state().doc.scene);
    menu(h, &["GameObject"], item);
    assert_eq!(count(&h.state().doc.scene), before + 1, "{item}: {name}");
    h.key_press(Key::F2);
    h.run_steps(3);
    assert!(h.state().renaming.is_some(), "F2 names {name}");
    type_over(h, name);
    assert_eq!(selected(h).name, name);
}

fn selected(h: &H) -> &trino_scene::Entity {
    let doc = &h.state().doc;
    let at = doc.sel.active().expect("something is selected");
    doc.scene.get(at).unwrap()
}

/// Inspector › Add component › `kind`.
fn add_block(h: &mut H, kind: &str) {
    let before = selected(h).blocks().count();
    // (Under a few blocks it is below what the Inspector shows.)
    h.get_by_label_contains("Add component").scroll_to_me();
    h.run_steps(4);
    click(h, "Add component");
    // (The menu is the last thing drawn: with a block, a section says the same.)
    let props = h.query_all_by_label_contains("  Props").last();
    props.expect("Props in the menu").click_accesskit();
    h.run_steps(4);
    let kind_item = h.query_all_by_label(kind).last();
    kind_item
        .unwrap_or_else(|| panic!("{kind} in the menu"))
        .click_accesskit();
    h.run_steps(4);
    egui::Popup::close_all(&h.ctx);
    h.run_steps(3);
    assert_eq!(selected(h).blocks().count(), before + 1, "{kind}");
}

/// Click an entity's row in the Hierarchy: the leftmost of what has its name.
fn click_row(h: &mut H, name: &str) {
    let rows = h.query_all_by_label(name);
    let row = rows.min_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x));
    row.unwrap_or_else(|| panic!("a row for {name}")).click();
    h.run_steps(4);
    assert_eq!(selected(h).name, name);
}

/// GameObject › Arrange › Array…: `copies` more, each a step along `axis`.
fn array(h: &mut H, copies: usize, axis: &str, step: f64) {
    menu(h, &["GameObject", "Arrange"], "Array…");
    set_value(h, "Array copies", copies as f64);
    set_value(h, &format!("Step {axis}"), step);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "{:?}", h.state().dialog_error);
    assert_eq!(h.state().doc.selection().len(), copies + 1);
}

/// The schema that the page tells people to write is one the engine reads.
#[test]
fn the_pages_schema_is_read() {
    let page = include_str!("../../../docs/EDITING_LEVELS.md");
    let text = page.split("```ron").nth(1).unwrap();
    let text = text.split("```").next().unwrap();
    let schema = trino_scene::schema::PropsSchema::from_ron(text).unwrap();
    let kinds: Vec<_> = schema.kinds.iter().map(|k| k.kind.as_str()).collect();
    assert_eq!(kinds, ["gate", "guard"]);
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_level_of_ten_thousand_is_made_edited_saved_and_played() {
    let size = egui::vec2(1600.0, 1000.0);
    let opened = temp_project_app_timed(size, 1.0 / 60.0, |_, to| {
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
    });
    let Some((mut h, tmp, repo)) = opened else {
        return;
    };
    // 1. A new scene, named in its dialog.
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run_steps(4);
    assert!(h.state().dialog.is_some(), "Ctrl+N asks for a name");
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    type_over(&mut h, "yard");
    let file = tmp.path().join("scenes/yard.scene.ron");
    assert!(file.is_file(), "{:?}", h.state().dialog_error);
    assert_eq!(count(&h.state().doc.scene), 1);

    // 2. A row with one cell, and in the cell a part with one block, one with
    // two, with three and with four.
    create(&mut h, "Create Empty", "row");
    add_block(&mut h, "sign");
    create(&mut h, "Create Empty Child", "cell");
    add_block(&mut h, "loot");
    for (i, part) in PARTS.iter().enumerate() {
        click_row(&mut h, "cell");
        create(&mut h, "Create Empty Child", part);
        for kind in &KINDS[..=i] {
            add_block(&mut h, kind);
        }
    }

    // 3. A row of cells, then rows of them.
    click_row(&mut h, "cell");
    array(&mut h, CELLS - 1, "X", 3.0);
    click_row(&mut h, "row");
    array(&mut h, ROWS - 1, "Z", 3.0);
    let made = h.state().doc.scene.clone();
    assert_eq!(count(&made), ALL);
    let mut blocks = [0; 5];
    made.walk(|_, e| blocks[e.blocks().count()] += 1);
    // (The scene's own first entity has none; a row and a cell have one.)
    let cells = ROWS * CELLS;
    assert_eq!(blocks, [1, ROWS + 2 * cells, cells, cells, cells]);
    // A name path leads to one entity: no two siblings share a name.
    let alone = |list: &[Entity]| {
        let names: std::collections::HashSet<_> = list.iter().map(|e| &e.name).collect();
        names.len() == list.len()
    };
    assert!(alone(&made.entities));
    made.walk(|_, e| assert!(alone(&e.children), "under {}", e.name));

    // 4. An edit, which is one undo step.
    let first = find(&made, "cell");
    click_row(&mut h, "row");
    click_row(&mut h, "cell");
    assert_eq!(h.state().doc.sel.active(), Some(&first));
    set_value(&mut h, "Prop coins", 42.0);
    let coins = |s: &Scene| {
        s.get(&first)
            .unwrap()
            .blocks()
            .next()
            .unwrap()
            .get("coins")
            .cloned()
    };
    assert_eq!(coins(&h.state().doc.scene), Some(PropValue::I32(42)));
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert!(h.state().doc.scene == made, "Ctrl+Z takes it all back");
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(3);
    assert_eq!(coins(&h.state().doc.scene), Some(PropValue::I32(42)));

    // 5. Saved: the file is the level.
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(4);
    assert!(!h.state().doc.dirty());
    let text = std::fs::read_to_string(&file).unwrap();
    let saved = Scene::from_ron(&text).unwrap();
    assert!(
        saved == h.state().doc.scene,
        "what is on disk is what was made"
    );

    // 6. Checked: Problems is empty, and so is `scene check` on the file.
    wait_for(&mut h, "the check of what was saved", |app| {
        !app.problems.running()
    });
    let app = h.state();
    let found = app.problems(0..5);
    assert_eq!(app.problems_count(), 0, "{found:?}");
    let mut checker = trino_asset_pipeline::scene_check::Checker::new(&app.project.root, &app.lib);
    checker.scene_file(&file);
    let said: Vec<_> = checker.report.problems.iter().map(|p| &p.message).collect();
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(checker.report.scenes.len(), 1);

    // 7. Played in the Game view, whose sample runtime has a fixed size: it says
    // what it leaves out.
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    h.run_steps(8);
    let play = h.state().game_view.play.as_ref().expect("a play session");
    assert!(play.frames > 0);
    assert_eq!(play.game.world.len() + play.left_out, ALL);
    let told = format!("{} of this scene's are not in it", play.left_out);
    assert!(play.left_out > 0);
    assert!(
        h.state().log.entries.iter().any(|t| t.text.contains(&told)),
        "{told}"
    );
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    h.run_steps(4);
    assert!(h.state().game_view.play.is_none());

    // 8. Played whole, in the scene player's own window.
    #[cfg(unix)]
    played_by_the_scene_player(&mut h, tmp.path(), &saved);
    drop(h);
    leave_temp_project(&repo);
}

/// Play › Play this scene: the scene player is started on the file of what is
/// open, and all that was made is in it. (A script stands in for cargo.
/// `trino-app-pc` tests what the player shows of a level of this size and
/// shape.)
#[cfg(unix)]
fn played_by_the_scene_player(h: &mut H, project: &std::path::Path, made: &Scene) {
    use std::os::unix::fs::PermissionsExt;
    let script = project.join("fake-cargo.sh");
    let text = "#!/bin/sh\n\
                echo \"$*\" > call.txt\n\
                echo \"$TRINO_SCENE\" >> call.txt\n\
                echo '     Running `target/debug/player`' >&2\n\
                exec sleep 600\n";
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cargo = std::env::var_os("CARGO");
    // SAFETY: --ignored --test-threads=1 only.
    unsafe { std::env::set_var("CARGO", &script) };
    click(h, crate::theme::icon::CARET_DOWN);
    h.run_steps(3);
    // (With its icon: Play here's notice names it too.)
    let item = format!("{}  Play this scene", crate::theme::icon::CUBE_TRANSPARENT);
    click(h, &item);
    // SAFETY: as above.
    unsafe {
        match cargo {
            Some(c) => std::env::set_var("CARGO", c),
            None => std::env::remove_var("CARGO"),
        }
    }
    wait_for(h, "the scene player", |a| {
        a.play.as_ref().is_some_and(|p| !p.building)
    });
    let call = std::fs::read_to_string(project.join("call.txt")).unwrap();
    let (args, scene) = call.trim_end().split_once('\n').unwrap();
    assert!(args.contains("-p trino-app-pc"), "{args}");
    let read = Scene::load(&project.join(scene)).unwrap();
    assert!(read == *made, "the player is given what was made: {scene}");
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    h.run_steps(4);
    assert!(h.state().play.is_none(), "Ctrl+P ends it");
}
