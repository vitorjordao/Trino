//! The Hierarchy with a pointer and a keyboard (issue #333, ADR 0110): rows
//! put in order, several at once; a range and the children selected; the
//! search; copies of several entities. What a copy, a move or a search is has
//! its tests in `trino-scene` (`tests/clip.rs`, `search.rs`).
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui::{self, Key, Modifiers, Pos2, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_scene::clip::Refs;
use trino_scene::{Entity, Override, Prefab, PrefabInstance};
use trino_scene::{PropField, PropValue, PropsComponent, Scene, VisComponent, tally};

use crate::app::{App, Cmd};
use crate::large_scene::settle;
use crate::panels::hierarchy::Outline;
use crate::ui_tests::{click, evidence, leave_temp_project, temp_project_app_timed};

type Window = (Harness<'static, App>, tempfile::TempDir, std::path::PathBuf);

const FILE: &str = "scenes/rows.scene.ron";

/// The editor on a scene of these entities.
fn editor(entities: Vec<Entity>) -> Option<Window> {
    let mut scene = Scene::new("rows");
    scene.entities = entities;
    let size = egui::vec2(1600.0, 1000.0);
    let mut opened = temp_project_app_timed(size, 1.0 / 60.0, |_, to| {
        std::fs::write(to.join(FILE), scene.to_ron()).unwrap();
    })?;
    let h = &mut opened.0;
    h.state_mut().cmds.push(Cmd::OpenScene(FILE.into()));
    h.run_steps(3);
    assert_eq!(h.state().doc.scene.name, "rows");
    settle(h);
    Some(opened)
}

fn with(name: &str, children: Vec<Entity>) -> Entity {
    let mut e = Entity::new(name);
    e.children = children;
    e
}

fn new(names: &[&str]) -> Vec<Entity> {
    names.iter().map(|n| Entity::new(*n)).collect()
}

/// `a(a0 a1(x) a2) b(b0) c d`.
fn tree() -> Vec<Entity> {
    let mut a = new(&["a0", "a1", "a2"]);
    a[1].children = new(&["x"]);
    let mut all = vec![with("a", a), with("b", new(&["b0"]))];
    all.extend(new(&["c", "d"]));
    all
}

/// Every name path, in order.
fn names(h: &Harness<'static, App>) -> String {
    let s = &h.state().doc.scene;
    let mut out = Vec::new();
    s.walk(|p, _| out.push(Refs::Scene.name(s, p).unwrap()));
    out.join(" ")
}

/// The names of what is selected, the active one first.
fn selected(h: &Harness<'static, App>) -> String {
    let doc = &h.state().doc;
    let all = doc.selection();
    let name = |p: &Vec<usize>| doc.scene.get(p).unwrap().name.clone();
    all.iter().map(name).collect::<Vec<_>>().join(" ")
}

fn query_row(h: &Harness<'static, App>, name: &str) -> Option<Rect> {
    // (A part of a prefab's instance says that it is one.)
    let part = format!("{name}, a part");
    let all = h
        .query_all_by_label(name)
        .chain(h.query_all_by_label(&part));
    let mut all = all.map(|n| n.rect());
    all.find(|r| r.max.x < 420.0 && r.min.y > 100.0 && r.height() > 20.0)
}

fn row(h: &Harness<'static, App>, name: &str) -> Rect {
    query_row(h, name).unwrap_or_else(|| panic!("no row `{name}`"))
}

fn click_row(h: &mut Harness<'static, App>, name: &str, held: Modifiers) {
    let at = row(h, name).center();
    press(h, at, egui::PointerButton::Primary, held);
    h.run_steps(2);
}

fn press(h: &mut Harness<'static, App>, at: Pos2, button: egui::PointerButton, held: Modifiers) {
    h.input_mut().modifiers = held;
    h.hover_at(at);
    h.run_steps(1);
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
}

/// Carry the row of `name` to a place, without letting go.
fn carry(h: &mut Harness<'static, App>, name: &str, to: Pos2) {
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
}

fn drag(h: &mut Harness<'static, App>, name: &str, to: Pos2) {
    carry(h, name, to);
    h.drop_at(to);
    h.run_steps(3);
}

/// On the upper edge of a row, at a level.
fn above(h: &Harness<'static, App>, name: &str, level: usize) -> Pos2 {
    let r = row(h, name);
    r.min + egui::vec2(30.0 + 14.0 * level as f32, 2.0)
}

fn below(h: &Harness<'static, App>, name: &str, level: usize) -> Pos2 {
    let r = row(h, name);
    egui::pos2(r.min.x + 30.0 + 14.0 * level as f32, r.max.y - 2.0)
}

fn undo(h: &mut Harness<'static, App>) {
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
}

/// Where the line that says where a row would land starts, near a height of the
/// window's picture. `None`: there is no line.
fn line_from(h: &mut Harness<'static, App>, y: f32) -> Option<f32> {
    let picture = h.render().unwrap();
    let accent = crate::theme::c::ACCENT;
    let is = |x: u32, y: u32| {
        let p = picture.get_pixel(x, y).0;
        let far = |a: u8, b: u8| a.abs_diff(b) < 12;
        far(p[0], accent.r()) && far(p[1], accent.g()) && far(p[2], accent.b())
    };
    // (Twenty in a row: no glyph is as long.)
    let mut near = (y as u32 - 3)..(y as u32 + 4);
    let from = |y: u32| (0..400).find(|x| (*x..x + 20).all(|x| is(x, y)));
    near.find_map(from).map(|x| x as f32)
}

/// Rows go between two others, at the level the line says, and several keep
/// their order. Each is one step back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn rows_go_between_two_others_and_several_at_once() {
    let Some((mut h, _tmp, repo)) = editor(tree()) else {
        return;
    };
    let start = "a a/a0 a/a1 a/a1/x a/a2 b b/b0 c d";
    assert_eq!(names(&h), start);
    let moves = |h: &mut Harness<'static, App>, name: &str, to: Pos2, want: &str| {
        drag(h, name, to);
        assert_eq!(names(h), want);
        undo(h);
        assert_eq!(names(h), start, "one step back");
    };
    // The order of siblings, down and up.
    let to = above(&h, "c", 0);
    moves(&mut h, "a", to, "b b/b0 a a/a0 a/a1 a/a1/x a/a2 c d");
    let to = above(&h, "a0", 1);
    moves(&mut h, "a2", to, "a a/a2 a/a0 a/a1 a/a1/x b b/b0 c d");
    let to = below(&h, "d", 0);
    moves(&mut h, "a", to, "b b/b0 c d a a/a0 a/a1 a/a1/x a/a2");
    // Two groups end over `b`: the pointer picks the level.
    let to = above(&h, "b", 1);
    moves(&mut h, "d", to, "a a/a0 a/a1 a/a1/x a/a2 a/d b b/b0 c");
    let to = above(&h, "b", 0);
    moves(&mut h, "d", to, "a a/a0 a/a1 a/a1/x a/a2 d b b/b0 c");
    let to = below(&h, "x", 2);
    moves(&mut h, "d", to, "a a/a0 a/a1 a/a1/x a/a1/d a/a2 b b/b0 c");
    let to = below(&h, "x", 0);
    moves(&mut h, "d", to, "a a/a0 a/a1 a/a1/x a/d a/a2 b b/b0 c");
    // The middle of a row is the row.
    let to = row(&h, "b").center();
    moves(&mut h, "d", to, "a a/a0 a/a1 a/a1/x a/a2 b b/b0 b/d c");
    // And the empty area the root.
    let to = row(&h, "d").center() + egui::vec2(0.0, 60.0);
    moves(&mut h, "x", to, "a a/a0 a/a1 a/a2 b b/b0 c d x");

    // The line starts at the level the row lands in.
    let left = row(&h, "b").min.x + 30.0;
    for level in [0, 1] {
        let to = above(&h, "b", level);
        carry(&mut h, "d", to);
        evidence(&mut h, &format!("hierarchy-line-{level}.png"));
        let y = row(&h, "b").min.y;
        let x = line_from(&mut h, y).expect("a line");
        let want = left + 14.0 * level as f32;
        assert!((x - want).abs() < 6.0, "level {level}: {x} for {want}");
        h.key_press(Key::Escape);
        h.drop_at(row(&h, "d").center());
        h.run_steps(3);
        assert_eq!(names(&h), start);
    }

    // Several: `c`, `a0` and what is under `b`, dragged by one of them.
    click_row(&mut h, "c", Modifiers::NONE);
    click_row(&mut h, "a0", Modifiers::COMMAND);
    click_row(&mut h, "b0", Modifiers::COMMAND);
    let to = below(&h, "d", 0);
    drag(&mut h, "c", to);
    assert_eq!(names(&h), "a a/a1 a/a1/x a/a2 b d a0 b0 c");
    assert_eq!(selected(&h), "b0 a0 c", "the active one stays");
    undo(&mut h);
    assert_eq!(names(&h), start);
    // A row that is not of the selection goes alone.
    click_row(&mut h, "c", Modifiers::NONE);
    click_row(&mut h, "a0", Modifiers::COMMAND);
    let to = above(&h, "a", 0);
    drag(&mut h, "d", to);
    assert_eq!(names(&h), "d a a/a0 a/a1 a/a1/x a/a2 b b/b0 c");
    undo(&mut h);

    // Into itself: refused, and said.
    let errors = h.state().log.counts().1;
    assert!(!h.state().doc.can_undo());
    for to in [row(&h, "x").center(), below(&h, "x", 2)] {
        drag(&mut h, "a", to);
        assert_eq!(names(&h), start);
    }
    assert_eq!(h.state().log.counts().1, errors + 2);
    // On its own row, and to where it is already: nothing.
    for to in [
        row(&h, "c").center() + egui::vec2(9.0, 3.0),
        above(&h, "d", 0),
    ] {
        drag(&mut h, "c", to);
        assert_eq!(names(&h), start);
    }
    assert_eq!(h.state().log.counts().1, errors + 2);
    assert!(!h.state().doc.can_undo());
    drop(h);
    leave_temp_project(&repo);
}

/// In a prefab's document nothing goes beside the root, and the root nowhere.
/// The parts of an instance take no rows.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefabs_rows_stay_under_its_root() {
    let Some((mut h, tmp, repo)) = editor(new(&["one", "two"])) else {
        return;
    };
    prefab(&mut h, &tmp, with("lamp", new(&["base", "arm", "bulb"])));
    let mut lamp = Entity::new("lamp here");
    lamp.prefab = Some(trino_scene::PrefabInstance::new("prefabs/rows"));
    h.state_mut().doc.scene.entities.push(lamp);
    h.state_mut().expanded.insert(vec![2]);
    h.run_steps(3);
    let was = names(&h);
    for to in [
        row(&h, "arm").center(),
        above(&h, "arm", 1),
        above(&h, "base", 1),
    ] {
        // Among the parts there is no place for it: it is the instance's own,
        // after the prefab's.
        drag(&mut h, "one", to);
        assert_eq!(names(&h), "two lamp here");
        let lamp = &h.state().doc.scene.entities[1];
        let says = &lamp.prefab.as_ref().unwrap().overrides;
        assert_eq!((says.len(), &*says[0].added[0].name), (1, "one"));
        let rows = ["base", "arm", "bulb"].map(|part| row(&h, part).min.y);
        assert!(rows.is_sorted(), "{rows:?}");
        undo(&mut h);
        assert_eq!(names(&h), was);
    }
    // After the last part is after the instance.
    let to = below(&h, "bulb", 0);
    drag(&mut h, "one", to);
    assert_eq!(names(&h), "two lamp here one");
    undo(&mut h);

    h.state_mut()
        .cmds
        .push(Cmd::EditPrefab("prefabs/rows".into()));
    h.run_steps(4);
    let was = "lamp lamp/base lamp/arm lamp/bulb";
    assert_eq!(names(&h), was);
    let errors = h.state().log.counts().1;
    // Over the root there is no place, and under its last child one level.
    let to = above(&h, "lamp", 0);
    drag(&mut h, "bulb", to);
    assert_eq!(names(&h), was);
    let to = below(&h, "bulb", 0);
    drag(&mut h, "base", to);
    assert_eq!(names(&h), "lamp lamp/arm lamp/bulb lamp/base");
    undo(&mut h);
    let to = row(&h, "bulb").center() + egui::vec2(0.0, 80.0);
    drag(&mut h, "base", to);
    assert_eq!(names(&h), was);
    assert_eq!(h.state().log.counts().1, errors + 1, "one root");
    drop(h);
    leave_temp_project(&repo);
}

/// Make `prefabs/rows` a prefab of the project.
fn prefab(h: &mut Harness<'static, App>, tmp: &tempfile::TempDir, root: Entity) {
    let file = tmp.path().join("prefabs/rows.prefab.ron");
    std::fs::write(file, Prefab::new(root).to_ron()).unwrap();
    let start = std::time::Instant::now();
    while !h.state().lib.prefabs.contains_key("prefabs/rows") && start.elapsed().as_secs() < 10 {
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// An item of the menu of a row.
fn menu(h: &mut Harness<'static, App>, name: &str, item: &str) {
    let at = row(h, name).center();
    press(h, at, egui::PointerButton::Secondary, Modifiers::NONE);
    h.run_steps(2);
    click(h, item);
    h.run_steps(3);
}

/// In a prefab's own document: whatever is selected with it, the root is not
/// deleted nor copied beside itself, what is pasted goes under it, and copies
/// refer to one another from it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefabs_document_keeps_one_root() {
    let Some((mut h, tmp, repo)) = editor(new(&["one"])) else {
        return;
    };
    let mut lever = Entity::new("lever");
    let mut p = PropsComponent::new("lever");
    let to = |key: &str, name: &str| PropField::new(key, PropValue::Entity(name.into()));
    p.fields = vec![to("opens", "./gate"), to("of", "."), to("by", "./guard")];
    lever.set_blocks(vec![p]);
    let mut parts = new(&["gate", "guard"]);
    parts.insert(1, lever);
    prefab(&mut h, &tmp, with("yard", parts));
    h.state_mut()
        .cmds
        .push(Cmd::EditPrefab("prefabs/rows".into()));
    h.run_steps(4);
    let start = "yard yard/gate yard/lever yard/guard";
    assert_eq!(names(&h), start);

    // The root and a part, deleted: the part alone.
    click_row(&mut h, "gate", Modifiers::NONE);
    click_row(&mut h, "yard", Modifiers::COMMAND);
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert_eq!(names(&h), "yard yard/lever yard/guard");
    undo(&mut h);
    assert_eq!(names(&h), start);
    // Duplicated: the same. The root alone is refused, and said.
    let errors = h.state().log.counts().1;
    click_row(&mut h, "yard", Modifiers::NONE);
    for (key, held) in [(Key::Delete, Modifiers::NONE), (Key::D, Modifiers::COMMAND)] {
        h.key_press_modifiers(held, key);
        h.run_steps(3);
        assert_eq!(names(&h), start);
    }
    let (count, step) = (2, [1.0, 0.0, 0.0]);
    h.state_mut().cmds.push(Cmd::ArrayCopies { count, step });
    h.run_steps(3);
    assert_eq!(names(&h), start);
    assert_eq!(h.state().log.counts().1, errors + 3);
    let twice = "yard yard/gate yard/gate-2 yard/lever yard/lever-2 yard/guard";
    for name in ["gate", "lever"] {
        click_row(&mut h, name, Modifiers::COMMAND);
    }
    h.key_press_modifiers(Modifiers::COMMAND, Key::D);
    h.run_steps(3);
    assert_eq!(names(&h), twice);
    assert_eq!(refs(&h, &[0, 3]), ["./gate-2", ".", "./guard"]);
    assert_eq!(refs(&h, &[0, 2]), ["./gate", ".", "./guard"]);
    undo(&mut h);
    assert_eq!(names(&h), start);

    // Pasted with the root selected, or nothing: under the root.
    click_row(&mut h, "gate", Modifiers::NONE);
    click_row(&mut h, "lever", Modifiers::COMMAND);
    let text = copied(&mut h, egui::Event::Copy);
    assert!(text.starts_with("// trino copy from [\"./gate\",\"./lever\"]"));
    for selected in [Some(vec![0]), None] {
        h.state_mut().cmds.push(Cmd::Select(selected));
        h.run_steps(2);
        h.event(egui::Event::Paste(text.clone()));
        h.run_steps(4);
        let pasted = "yard yard/gate yard/lever yard/guard yard/gate-2 yard/lever-2";
        assert_eq!(names(&h), pasted);
        assert_eq!(refs(&h, &[0, 4]), ["./gate-2", ".", "./guard"]);
        undo(&mut h);
        assert_eq!(names(&h), start);
    }
    drop(h);
    leave_temp_project(&repo);
}

/// A range under a search has what the search found: a row that is there for
/// what is under it hides the rest of its own, which Delete would take.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_range_under_a_search_has_what_it_found() {
    let spike = |name: &str| guard(name, "hazard", 1.0);
    let kept = with("keep", new(&["precious"]));
    let group = with(
        "group",
        vec![Entity::new("treasure"), spike("spike-2"), kept],
    );
    let Some((mut h, _tmp, repo)) = editor(vec![spike("spike-1"), group, spike("spike-3")]) else {
        return;
    };
    let start = names(&h);
    h.state_mut().hierarchy_filter = "tag:hazard".into();
    h.run_steps(3);
    let shift = Modifiers::SHIFT;
    click_row(&mut h, "spike-1", Modifiers::NONE);
    click_row(&mut h, "spike-3", shift);
    assert_eq!(selected(&h), "spike-1 spike-2 spike-3");
    h.key_press(Key::Delete);
    h.run_steps(3);
    let hidden = "group group/treasure group/keep group/keep/precious";
    assert_eq!(names(&h), hidden, "nothing it hides is lost");
    undo(&mut h);
    assert_eq!(names(&h), start);
    // The grey row was clicked: then it is meant.
    click_row(&mut h, "group", Modifiers::NONE);
    click_row(&mut h, "spike-3", shift);
    assert_eq!(selected(&h), "group spike-2 spike-3");
    drop(h);
    leave_temp_project(&repo);
}

/// An undo selects what was selected before the edit, not what is now where
/// the edit left the selection: Delete takes the one that was moved.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn after_an_undo_the_same_entity_is_selected() {
    let Some((mut h, _tmp, repo)) = editor(new(&["yard", "guard", "shed"])) else {
        return;
    };
    click_row(&mut h, "yard", Modifiers::NONE);
    let to = below(&h, "shed", 0);
    drag(&mut h, "yard", to);
    assert_eq!(
        (names(&h), selected(&h)),
        ("guard shed yard".into(), "yard".into())
    );
    undo(&mut h);
    assert_eq!(
        (names(&h), selected(&h)),
        ("yard guard shed".into(), "yard".into())
    );
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(3);
    assert_eq!(
        (names(&h), selected(&h)),
        ("guard shed yard".into(), "yard".into())
    );
    undo(&mut h);
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert_eq!(names(&h), "guard shed");
    undo(&mut h);
    assert_eq!(
        (names(&h), selected(&h)),
        ("yard guard shed".into(), "yard".into())
    );
    drop(h);
    leave_temp_project(&repo);
}

/// Shift takes the rows from the active one to the one clicked, Ctrl one more
/// or one less, and Select Children goes a level down. What is done to them is
/// one step back.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_range_and_the_children_are_selected() {
    let Some((mut h, _tmp, repo)) = editor(tree()) else {
        return;
    };
    let shift = Modifiers::SHIFT;
    click_row(&mut h, "a1", Modifiers::NONE);
    click_row(&mut h, "b0", shift);
    assert_eq!(selected(&h), "a1 x a2 b b0");
    // From the same one again, upward too.
    click_row(&mut h, "a", shift);
    assert_eq!(selected(&h), "a1 a a0");
    click_row(&mut h, "a1", shift);
    assert_eq!(selected(&h), "a1");
    // With Ctrl what was selected stays.
    click_row(&mut h, "d", Modifiers::COMMAND);
    assert_eq!(selected(&h), "d a1");
    click_row(&mut h, "c", shift | Modifiers::COMMAND);
    assert_eq!(selected(&h), "d c a1");
    click_row(&mut h, "c", Modifiers::COMMAND);
    assert_eq!(selected(&h), "d a1");
    // Rows out of sight in a closed group are not in it.
    h.state_mut().collapsed.insert(vec![0]);
    h.run_steps(2);
    click_row(&mut h, "a", Modifiers::NONE);
    click_row(&mut h, "b", shift);
    assert_eq!(selected(&h), "a b");
    // With the active one there, or none at all, it is a click.
    h.state_mut().doc.select_only(Some(vec![0, 1]));
    h.state_mut().hierarchy_revealed = Some(vec![0, 1]);
    h.run_steps(1);
    click_row(&mut h, "d", shift);
    assert_eq!(selected(&h), "d");
    h.state_mut().collapsed.clear();

    // The children, and theirs.
    click_row(&mut h, "a", Modifiers::NONE);
    click_row(&mut h, "b", Modifiers::COMMAND);
    h.key_press_modifiers(shift, Key::C);
    h.run_steps(2);
    assert_eq!(selected(&h), "a0 a1 a2 b0");
    let start = names(&h);
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert_eq!(names(&h), "a b c d");
    undo(&mut h);
    assert_eq!(names(&h), start);
    click_row(&mut h, "a1", Modifiers::NONE);
    click(&mut h, "Edit");
    click(&mut h, "Select Children");
    h.run_steps(2);
    assert_eq!(selected(&h), "x");
    // Nothing under it: said, and the selection stays.
    let errors = h.state().log.counts().1;
    h.key_press_modifiers(shift, Key::C);
    h.run_steps(2);
    assert_eq!(selected(&h), "x");
    assert_eq!(h.state().log.counts().1, errors + 1);
    drop(h);
    leave_temp_project(&repo);
}

fn guard(name: &str, tag: &str, speed: f32) -> Entity {
    let mut e = Entity::new(name);
    e.tags.push(tag.into());
    let mut p = PropsComponent::new("patrol");
    p.fields = vec![PropField::new("speed", PropValue::F32(speed))];
    e.set_blocks(vec![p]);
    e
}

/// The search asks for more than names, says what it does not understand, and
/// everything it finds can be selected and edited at once.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_search_finds_by_what_entities_have() {
    let guards = vec![
        guard("near", "slow", 1.0),
        guard("far", "hazard", 4.0),
        guard("high", "hazard", 9.0),
    ];
    let mut spikes = Entity::new("spikes");
    spikes.tags.push("hazard".into());
    let all = vec![with("guards", guards), spikes, Entity::new("tree")];
    let Some((mut h, tmp, repo)) = editor(all) else {
        return;
    };
    let names_of = ["guards", "near", "far", "high", "spikes", "tree"];
    let rows = |h: &Harness<'static, App>| {
        let shown = names_of.iter().filter(|n| query_row(h, n).is_some());
        shown.copied().collect::<Vec<_>>().join(" ")
    };
    let search = |h: &mut Harness<'static, App>, text: &str| {
        h.state_mut().hierarchy_filter = text.into();
        h.run_steps(3);
        rows(h)
    };
    assert_eq!(rows(&h), names_of.join(" "));
    // (With what is above them.)
    assert_eq!(search(&mut h, "tag:hazard"), "guards far high spikes");
    assert!(h.query_by_label("3 found").is_some());
    assert_eq!(search(&mut h, "kind:patrol speed"), "");
    assert!(h.query_by_label("No matches").is_some());
    assert_eq!(search(&mut h, "kind:patrol a"), "guards near far");
    assert_eq!(search(&mut h, "field:speed>5"), "guards high");
    // Found as it changes, and by undo.
    let near = |h: &mut Harness<'static, App>, speed: f32| {
        let mut e = h.state_mut().doc.scene.own(&[0, 0]).unwrap();
        e.props.as_mut().unwrap().fields[0].value = PropValue::F32(speed);
        drop(e);
        h.run_steps(3);
    };
    near(&mut h, 6.0);
    assert_eq!(rows(&h), "guards near high");
    undo(&mut h);
    assert_eq!(rows(&h), "guards high");
    // What is wrong with it takes the place of the rows.
    assert_eq!(search(&mut h, "colour:red"), "");
    assert!(
        h.query_by_label_contains("tag:, kind:, has: and field:")
            .is_some()
    );
    assert!(h.query_by_label("Select All Matching").is_none());

    // All of them at once: selected, hidden from the selection, one step.
    assert_eq!(search(&mut h, "tag:hazard"), "guards far high spikes");
    evidence(&mut h, "hierarchy-search.png");
    click(&mut h, "Select All Matching");
    h.run_steps(2);
    assert_eq!(selected(&h), "far high spikes");
    let start = names(&h);
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert_eq!(names(&h), "guards guards/near tree");
    undo(&mut h);
    assert_eq!(names(&h), start);
    // From the box too, with Enter; and from the menu, which is off without a
    // search.
    h.state_mut().doc.select_only(None);
    h.state_mut().hierarchy_filter = "kind:patrol".into();
    h.run_steps(2);
    let at = {
        let boxes = h.query_all_by_role(egui::accesskit::Role::TextInput);
        let mut boxes = boxes.map(|n| n.rect()).filter(|r| r.max.x < 420.0);
        boxes.next().expect("the search's box").center()
    };
    press(&mut h, at, egui::PointerButton::Primary, Modifiers::NONE);
    h.run_steps(2);
    // Left by a click on a row, which selects that one.
    click_row(&mut h, "far", Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(selected(&h), "far");
    press(&mut h, at, egui::PointerButton::Primary, Modifiers::NONE);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(selected(&h), "near far high");
    assert_eq!(names(&h), start, "Enter is the box's");
    h.state_mut().hierarchy_filter.clear();
    h.run_steps(2);
    let errors = h.state().log.counts().1;
    h.state_mut().cmds.push(Cmd::SelectMatching);
    h.run_steps(2);
    assert_eq!(selected(&h), "near far high");
    assert_eq!(h.state().log.counts().1, errors + 1);
    // Asked of a search that is not one, it says what is wrong with it.
    assert_eq!(search(&mut h, "field:speed > 3"), "");
    h.state_mut().cmds.push(Cmd::SelectMatching);
    h.run_steps(2);
    assert_eq!(selected(&h), "near far high");
    let said = &h.state().log.last().unwrap().text;
    assert!(said.contains("with no spaces"), "{said}");
    // What a prefab has may change with the scene as it is.
    let mut lamp = Entity::new("lamp here");
    lamp.prefab = Some(trino_scene::PrefabInstance::new("prefabs/rows"));
    h.state_mut().doc.scene.entities.push(lamp);
    assert_eq!(search(&mut h, "tag:bright"), "");
    assert!(query_row(&h, "lamp here").is_none());
    let mut bulb = Entity::new("bulb");
    bulb.tags.push("bright".into());
    prefab(&mut h, &tmp, bulb);
    h.run_steps(3);
    assert!(query_row(&h, "lamp here").is_some());
    drop(h);
    leave_temp_project(&repo);
}

/// A search over ten thousand entities is made when the text or the scene
/// changes: a frame after that goes through none of them, and neither does one
/// of a drag, which changes nothing a search asks for.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_search_over_ten_thousand_is_made_once() {
    let group = |g: usize| {
        let one = |i: usize| guard(&format!("e{g}-{i}"), ["hazard", "calm"][i % 2], i as f32);
        with(&format!("g{g}"), (0..99).map(one).collect())
    };
    let Some((mut h, _tmp, repo)) = editor((0..100).map(group).collect()) else {
        return;
    };
    let entities = h.state().doc.entities();
    assert_eq!(entities, 10_000);
    let visited = |h: &mut Harness<'static, App>| {
        let from = tally::visited();
        h.run_steps(1);
        tally::visited() - from
    };
    h.state_mut().hierarchy_filter = "tag:hazard field:speed>49".into();
    // Once to look, and once over the rows there are.
    let start = std::time::Instant::now();
    Outline::default().follow(h.state_mut());
    println!("a search over ten thousand: {:.1?}", start.elapsed());
    let first = visited(&mut h);
    assert!((entities..=entities * 3).contains(&first), "{first}");
    h.run_steps(2);
    assert!(h.query_by_label("2500 found").is_some());
    assert_eq!(visited(&mut h), 0);
    let from = tally::visited();
    for i in 0..5 {
        let mut e = h.state_mut().doc.scene.own(&[7, 60]).unwrap();
        e.transform.pos[0] = i as f32;
        drop(e);
        h.run_steps(1);
    }
    let moved = tally::visited() - from;
    assert!(moved < 100, "{moved} visited by five frames of a drag");
    // A change it does ask for.
    let mut e = h.state_mut().doc.scene.own(&[7, 60]).unwrap();
    e.tags.clear();
    drop(e);
    h.run_steps(3);
    assert!(h.query_by_label("2499 found").is_some());
    h.state_mut().cmds.push(Cmd::SelectMatching);
    h.run_steps(2);
    assert_eq!(h.state().doc.selection().len(), 2_499);
    // All of them to another group, which has 25 already.
    let was = h.state().doc.scene.clone();
    let paths = h.state().doc.selection();
    let to = Some(vec![3]);
    let at = usize::MAX;
    h.state_mut().cmds.push(Cmd::Move { paths, to, at });
    let start = std::time::Instant::now();
    h.run_steps(2);
    println!("2,499 moved: {:.1?} in two frames", start.elapsed());
    let scene = &h.state().doc.scene;
    assert_eq!(scene.entities[3].children.len(), 99 - 25 + 2_499);
    undo(&mut h);
    assert!(h.state().doc.scene == was, "one step back");
    drop(h);
    leave_temp_project(&repo);
}

/// The text the editor puts on the clipboard.
pub fn copied(h: &mut Harness<'static, App>, event: egui::Event) -> String {
    h.event(event);
    for _ in 0..6 {
        h.step();
        for c in &h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                return t.clone();
            }
        }
    }
    panic!("nothing on the clipboard");
}

fn refs(h: &Harness<'static, App>, path: &[usize]) -> Vec<String> {
    let e = h.state().doc.scene.get(path).unwrap();
    let fields = e.blocks().flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

/// `yard(gate(hinge) lever)`, `guard`: the lever opens the gate and calls the
/// guard.
fn yard() -> Vec<Entity> {
    let mut lever = Entity::new("lever");
    let mut p = PropsComponent::new("lever");
    let to = |key: &str, name: &str| PropField::new(key, PropValue::Entity(name.into()));
    p.fields = vec![
        to("opens", "yard/gate"),
        to("hinge", "yard/gate/hinge"),
        to("calls", "guard"),
    ];
    lever.set_blocks(vec![p]);
    let gate = with("gate", new(&["hinge"]));
    vec![with("yard", vec![gate, lever]), Entity::new("guard")]
}

/// Several entities are copied, cut and pasted with what is under them; among
/// them references name the copies, and those to others stay. One step each.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn several_entities_are_copied_cut_and_pasted() {
    let Some((mut h, _tmp, repo)) = editor(yard()) else {
        return;
    };
    let start = "yard yard/gate yard/gate/hinge yard/lever guard";
    assert_eq!(names(&h), start);
    // Selected from the last to the first, the hinge by itself too.
    for (i, name) in ["lever", "hinge", "gate"].into_iter().enumerate() {
        let held = [Modifiers::NONE, Modifiers::COMMAND][i.min(1)];
        click_row(&mut h, name, held);
    }
    let text = copied(&mut h, egui::Event::Copy);
    assert_eq!(names(&h), start);
    let pasted = "yard yard/gate yard/gate/hinge yard/lever yard/gate-2 yard/gate-2/hinge \
                  yard/lever-2 guard";
    h.event(egui::Event::Paste(text.clone()));
    h.run_steps(4);
    assert_eq!(names(&h), pasted);
    assert_eq!(selected(&h), "gate-2 lever-2");
    let copies = ["yard/gate-2", "yard/gate-2/hinge", "guard"];
    assert_eq!(refs(&h, &[0, 3]), copies);
    let own = ["yard/gate", "yard/gate/hinge", "guard"];
    assert_eq!(refs(&h, &[0, 1]), own, "the first ones as they were");
    undo(&mut h);
    assert_eq!(names(&h), start);

    // Cut, and pasted beside the guard: the same names, by their new paths.
    click_row(&mut h, "gate", Modifiers::NONE);
    click_row(&mut h, "lever", Modifiers::COMMAND);
    let text = copied(&mut h, egui::Event::Cut);
    h.run_steps(3);
    assert_eq!(names(&h), "yard guard");
    click_row(&mut h, "guard", Modifiers::NONE);
    h.event(egui::Event::Paste(text));
    h.run_steps(4);
    assert_eq!(names(&h), "yard guard gate gate/hinge lever");
    assert_eq!(refs(&h, &[3]), ["gate", "gate/hinge", "guard"]);
    undo(&mut h);
    assert_eq!(names(&h), "yard guard");
    undo(&mut h);
    assert_eq!(names(&h), start, "the cut is one step");

    // From the row's own menu, on all that is selected.
    click_row(&mut h, "gate", Modifiers::NONE);
    click_row(&mut h, "guard", Modifiers::COMMAND);
    menu(&mut h, "gate", "Delete");
    assert_eq!(names(&h), "yard yard/lever");
    undo(&mut h);
    assert_eq!(names(&h), start);
    // Copied from there, too; and a row that is not selected by itself.
    click_row(&mut h, "gate", Modifiers::NONE);
    click_row(&mut h, "guard", Modifiers::COMMAND);
    for (name, from) in [
        ("gate", "[\"yard/gate\",\"guard\"]"),
        ("lever", "[\"yard/lever\"]"),
    ] {
        let at = row(&h, name).center();
        press(&mut h, at, egui::PointerButton::Secondary, Modifiers::NONE);
        h.run_steps(2);
        let item = h.get_by_label_contains("Copy as RON").rect().center();
        h.hover_at(item);
        let button = egui::PointerButton::Primary;
        let click = |pressed| egui::Event::PointerButton {
            pos: item,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.event(click(true));
        let text = copied(&mut h, click(false));
        let first = text.lines().next().unwrap();
        assert_eq!(first, format!("// trino copy from {from}"));
        assert_eq!(selected(&h), "guard gate");
    }

    // The text of a whole scene is no entity, nor is one with a component there
    // is not: nothing is pasted, and it is said.
    let (warned, _) = h.state().log.counts();
    let whole = h.state().doc.scene.to_ron();
    for text in [whole, "(name: \"a\", wings: (span: 2.0))".into()] {
        h.event(egui::Event::Paste(text));
        h.run_steps(4);
        assert_eq!(names(&h), start);
    }
    assert_eq!(h.state().log.counts().0, warned + 2);
    drop(h);
    leave_temp_project(&repo);
}

/// Duplicated in place, the copies are where their originals are, and refer to
/// one another; with Ctrl+D they are a meter to the side.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn duplicates_stay_in_place_when_asked() {
    let mut all = yard();
    all[0].children[0].transform.pos = [3.0, 0.0, 1.0];
    let Some((mut h, _tmp, repo)) = editor(all) else {
        return;
    };
    let start = names(&h);
    let twice = "yard yard/gate yard/gate/hinge yard/gate-2 yard/gate-2/hinge yard/lever \
                 yard/lever-2 guard";
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    for (keys, x) in [(shift, 3.0), (Modifiers::COMMAND, 4.0)] {
        click_row(&mut h, "gate", Modifiers::NONE);
        click_row(&mut h, "lever", Modifiers::COMMAND);
        h.key_press_modifiers(keys, Key::D);
        h.run_steps(3);
        assert_eq!(names(&h), twice);
        assert_eq!(selected(&h), "gate-2 lever-2");
        let copy = h.state().doc.scene.get(&[0, 1]).unwrap();
        assert_eq!(copy.transform.pos, [x, 0.0, 1.0]);
        let copies = ["yard/gate-2", "yard/gate-2/hinge", "guard"];
        assert_eq!(refs(&h, &[0, 3]), copies);
        undo(&mut h);
        assert_eq!(names(&h), start);
    }
    click_row(&mut h, "guard", Modifiers::NONE);
    click(&mut h, "Edit");
    click(&mut h, "Duplicate in Place");
    h.run_steps(3);
    assert_eq!(selected(&h), "guard-2");
    undo(&mut h);
    assert_eq!(names(&h), start);
    // In the menu of a row that is not selected, it is that row.
    click_row(&mut h, "guard", Modifiers::NONE);
    menu(&mut h, "gate", "Duplicate in Place");
    assert_eq!(selected(&h), "gate-2");
    assert_eq!(h.state().doc.scene.entities.len(), 2);
    undo(&mut h);
    assert_eq!(names(&h), start);
    drop(h);
    leave_temp_project(&repo);
}

/// A closed group stays closed where it goes, through an undo and when another
/// program changes the order; the one that comes in its place stays open.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_closed_group_stays_closed_where_it_goes() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let shut = |h: &Harness<'static, App>| {
        let shown = |n: &str| query_row(h, n).is_some();
        (!shown("a0"), !shown("b0"))
    };
    assert_eq!(shut(&h), (false, false));
    h.state_mut().collapsed.insert(vec![0]);
    h.run_steps(3);
    assert_eq!(shut(&h), (true, false));
    let to = below(&h, "d", 0);
    drag(&mut h, "a", to);
    assert_eq!(names(&h), "b b/b0 c d a a/a0 a/a1 a/a1/x a/a2");
    assert_eq!(shut(&h), (true, false), "moved");
    undo(&mut h);
    assert_eq!(shut(&h), (true, false), "back");
    // Under another one, which has it at another path.
    let to = row(&h, "c").center();
    drag(&mut h, "a", to);
    assert_eq!(names(&h), "b b/b0 c c/a c/a/a0 c/a/a1 c/a/a1/x c/a/a2 d");
    assert_eq!(shut(&h), (true, false), "under another");
    undo(&mut h);
    // Another name, and gone.
    h.state_mut().doc.scene.own(&[0]).unwrap().name = "z".into();
    h.run_steps(3);
    assert_eq!(shut(&h), (true, false), "renamed");
    undo(&mut h);
    assert_eq!(shut(&h), (true, false));
    h.state_mut().cmds.push(Cmd::Select(Some(vec![0])));
    h.state_mut().cmds.push(Cmd::DeleteSelection);
    h.run_steps(3);
    assert_eq!(shut(&h), (true, false), "the next one is open");
    undo(&mut h);
    // Two closed ones that change places, with an open one after them.
    h.state_mut().doc.scene.entities[2].children = new(&["c0"]);
    h.state_mut().collapsed.insert(vec![0]);
    h.state_mut().collapsed.insert(vec![1]);
    h.run_steps(3);
    assert_eq!(shut(&h), (true, true));
    let to = above(&h, "a", 0);
    drag(&mut h, "b", to);
    assert!(names(&h).starts_with("b b/b0 a "), "{}", names(&h));
    assert_eq!(shut(&h), (true, true), "both");
    assert!(query_row(&h, "c0").is_some());
    undo(&mut h);
    assert_eq!(shut(&h), (true, true), "and back");
    undo(&mut h);
    h.state_mut().collapsed.remove(&vec![1]);
    h.run_steps(2);
    assert_eq!(shut(&h), (true, false));
    // The file, written by somebody else.
    h.state_mut().collapsed.insert(vec![0]);
    h.run_steps(2);
    h.state_mut().save_doc(crate::doc::Saving::Asked).unwrap();
    let mut s = h.state().doc.scene.clone();
    s.entities.rotate_left(1);
    std::fs::write(tmp.path().join(FILE), s.to_ron()).unwrap();
    let start = std::time::Instant::now();
    while h.state().doc.scene != s && start.elapsed().as_secs() < 10 {
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.run_steps(2);
    assert_eq!(names(&h), "b b/b0 c d a a/a0 a/a1 a/a1/x a/a2");
    assert_eq!(shut(&h), (true, false), "from outside");
    drop(h);
    leave_temp_project(&repo);
}

/// Somebody else writes the file, and the editor is given the time to see it.
fn written(h: &mut Harness<'static, App>, file: &std::path::Path, text: &str) {
    std::fs::write(file, text).unwrap();
    for _ in 0..40 {
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The scene's file, changed by somebody else over unsaved edits, is refused;
/// the same text written again when the edits are undone is loaded, in a tab
/// behind another too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_text_refused_once_is_loaded_when_the_edits_are_gone() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let file = tmp.path().join(FILE);
    let start = h.state().doc.scene.clone();
    let mut other = start.clone();
    other.entities.push(Entity::new("theirs"));
    let theirs = other.to_ron();
    let first = h.state().open_docs[0].path.clone();
    for behind in [false, true] {
        h.state_mut().doc.scene.entities.push(Entity::new("mine"));
        h.run_steps(3);
        let (warned, _) = h.state().log.counts();
        written(&mut h, &file, &theirs);
        assert!(names(&h).ends_with("mine"), "the edits are kept");
        assert_eq!(h.state().log.counts().0, warned + 1);
        // Again over the edits: nothing new to say.
        written(&mut h, &file, &theirs);
        assert_eq!(h.state().log.counts().0, warned + 1);
        undo(&mut h);
        // What is shown is not what the file has: unsaved, and said.
        assert!(h.state().doc.dirty());
        assert_eq!(h.state().log.counts().0, warned + 2);
        if behind {
            h.state_mut().cmds.push(Cmd::OpenScene(first.clone()));
            h.run_steps(3);
        }
        written(&mut h, &file, &theirs);
        if behind {
            h.state_mut().cmds.push(Cmd::OpenScene(FILE.into()));
            h.run_steps(3);
        }
        assert!(names(&h).ends_with("theirs"), "{}", names(&h));
        assert!(h.state().doc.scene == other);
        written(&mut h, &file, &start.to_ron());
        assert!(h.state().doc.scene == start);
    }
    drop(h);
    leave_temp_project(&repo);
}

/// Another program's text that was refused is not replaced later by edits that
/// have nothing to do with the ones it was refused for, without another word.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_text_refused_once_is_not_saved_over_in_silence() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let file = tmp.path().join(FILE);
    let on_disk = || std::fs::read_to_string(&file).unwrap();
    let mut other = h.state().doc.scene.clone();
    other.entities.push(Entity::new("theirs"));
    let theirs = other.to_ron();
    let add = |h: &mut Harness<'static, App>, name: &str| {
        h.state_mut().doc.scene.entities.push(Entity::new(name));
        h.run_steps(3);
    };
    let save = |h: &mut Harness<'static, App>| {
        h.key_press_modifiers(Modifiers::COMMAND, Key::S);
        h.run_steps(3);
    };
    add(&mut h, "mine");
    let (warned, errors) = h.state().log.counts();
    written(&mut h, &file, &theirs);
    assert_eq!(h.state().log.counts(), (warned + 1, errors));
    // The edits undone, what is shown is not what the file has: said once.
    undo(&mut h);
    h.run_steps(5);
    assert_eq!(h.state().log.counts(), (warned + 2, errors));
    // (And they are a redo away.)
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(3);
    assert!(names(&h).ends_with("mine"));
    undo(&mut h);
    // Other edits: the first save is refused, by Save All too.
    add(&mut h, "later");
    save(&mut h);
    assert_eq!(on_disk(), theirs);
    assert_eq!(h.state().log.counts(), (warned + 2, errors + 1));
    assert!(h.state().doc.dirty());
    undo(&mut h);
    add(&mut h, "later");
    let first = h.state().open_docs[0].path.clone();
    h.state_mut().cmds.push(Cmd::OpenScene(first));
    h.run_steps(3);
    assert!(h.state_mut().save_all().unwrap_err().contains("Revert"));
    assert_eq!(on_disk(), theirs, "from a tab behind");
    h.state_mut().cmds.push(Cmd::OpenScene(FILE.into()));
    h.run_steps(3);
    // Loaded, it is out of the way.
    h.state_mut().cmds.push(Cmd::Revert);
    h.run_steps(3);
    assert!(h.state().doc.scene == other);
    add(&mut h, "after");
    save(&mut h);
    assert!(on_disk().contains("theirs") && on_disk().contains("after"));

    // Asked for twice, a save replaces it; and right after the refusal, once.
    for twice in [true, false] {
        add(&mut h, "one");
        written(&mut h, &file, &theirs);
        if twice {
            undo(&mut h);
            add(&mut h, "two");
            save(&mut h);
            assert_eq!(on_disk(), theirs);
        }
        save(&mut h);
        assert!(!h.state().doc.dirty());
        assert!(on_disk().contains(if twice { "two" } else { "one" }));
    }

    // Opened again the document has the file's text, and nothing is held back.
    add(&mut h, "four");
    written(&mut h, &file, &theirs);
    undo(&mut h);
    let first = h.state().open_docs[0].path.clone();
    h.state_mut().cmds.push(Cmd::OpenScene(first));
    h.run_steps(3);
    let mut behind = h.state().open_docs.iter();
    let i = behind.position(|d| d.path == std::path::Path::new(FILE));
    h.state_mut().cmds.push(Cmd::CloseScene(i.unwrap()));
    h.run_steps(3);
    // The file has what was not shown: closing asks.
    click(&mut h, "Don't Save");
    h.run_steps(3);
    h.state_mut().cmds.push(Cmd::OpenScene(FILE.into()));
    h.run_steps(3);
    assert!(h.state().doc.scene == other);
    add(&mut h, "five");
    save(&mut h);
    assert!(on_disk().contains("theirs") && on_disk().contains("five"));
    drop(h);
    leave_temp_project(&repo);
}

/// Another program's text for the document in front, refused over an edit that
/// is undone since; there is another edit now, `later`. Returns that text.
fn refused(h: &mut Harness<'static, App>, tmp: &tempfile::TempDir) -> String {
    fn add(doc: &mut crate::doc::Doc, name: &str) {
        let list = match doc.is_prefab() {
            true => &mut doc.scene.entities[0].children,
            false => &mut doc.scene.entities,
        };
        list.push(Entity::new(name));
    }
    let doc = &mut h.state_mut().doc;
    let file = tmp.path().join(&doc.path);
    add(doc, "theirs");
    let theirs = doc.to_text();
    h.run_steps(3);
    undo(h);
    add(&mut h.state_mut().doc, "mine");
    h.run_steps(3);
    written(h, &file, &theirs);
    undo(h);
    assert!(h.state().doc.dirty(), "the file has what is not shown");
    add(&mut h.state_mut().doc, "later");
    h.run_steps(3);
    theirs
}

fn command(h: &mut Harness<'static, App>, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(3);
}

fn errors(h: &Harness<'static, App>) -> usize {
    h.state().log.counts().1
}

fn last_error(h: &Harness<'static, App>) -> String {
    let all = h.state().log.entries.iter();
    let mut errors = all.filter(|e| e.level == crate::log::Level::Error);
    errors.next_back().map_or(String::new(), |e| e.text.clone())
}

fn tab(h: &Harness<'static, App>, path: &str) -> Option<usize> {
    let mut tabs = h.state().open_docs.iter();
    tabs.position(|d| d.path == std::path::Path::new(path))
}

/// Closing a tab with Save asks as a save does: another program's text that was
/// refused is not replaced without a word.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_tab_closed_with_save_does_not_replace_a_refused_text() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let file = tmp.path().join(FILE);
    let on_disk = || std::fs::read_to_string(&file).unwrap();
    let theirs = refused(&mut h, &tmp);
    // Its tab, behind another, closed with Save.
    let first = h.state().open_docs[0].path.clone();
    command(&mut h, Cmd::OpenScene(first));
    let said = errors(&h);
    let at = tab(&h, FILE).unwrap();
    command(&mut h, Cmd::CloseScene(at));
    click(&mut h, "Save");
    h.run_steps(3);
    assert_eq!(on_disk(), theirs, "the other program's text is replaced");
    assert_eq!(errors(&h), said + 1, "and it is said");
    let at = tab(&h, FILE).expect("the tab stays");
    // Asked for again, it is what the person wants.
    command(&mut h, Cmd::CloseScene(at));
    click(&mut h, "Save");
    h.run_steps(3);
    assert!(on_disk().contains("later"));
    assert_eq!(tab(&h, FILE), None);
    drop(h);
    leave_temp_project(&repo);
}

/// So does the window, closed with Save.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_window_closed_with_save_does_not_replace_a_refused_text() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let file = tmp.path().join(FILE);
    let on_disk = || std::fs::read_to_string(&file).unwrap();
    let theirs = refused(&mut h, &tmp);
    let first = h.state().open_docs[0].path.clone();
    command(&mut h, Cmd::OpenScene(first));
    let said = errors(&h);
    command(&mut h, Cmd::CloseProject);
    click(&mut h, "Save");
    h.run_steps(3);
    assert_eq!((on_disk(), errors(&h)), (theirs, said + 1));
    assert!(!h.state().close_project, "the editor stays");
    command(&mut h, Cmd::CloseProject);
    click(&mut h, "Save");
    h.run_steps(3);
    assert!(on_disk().contains("later") && h.state().close_project);
    drop(h);
    leave_temp_project(&repo);
}

/// Save All looks at the scene under an open prefab too, and one text that is
/// refused neither holds back the others nor hides what a save of them lost.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn save_all_saves_what_it_may_and_says_the_rest() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    let read = |path: &std::path::Path| std::fs::read_to_string(tmp.path().join(path)).unwrap();
    let lost = |h: &Harness<'static, App>| {
        let all = h.state().log.entries.iter();
        all.filter(|e| e.text.contains("comment not kept") && e.text.contains("about d"))
            .count()
    };
    let rows = std::path::Path::new(FILE);
    let first = h.state().open_docs[0].path.clone();
    let prefab_file = std::path::Path::new("prefabs/rows.prefab.ron");
    // The scene in a tab is refused; the one under the prefab, which comes
    // before it, loses a comment.
    command(&mut h, Cmd::OpenScene(first.clone()));
    let theirs = refused(&mut h, &tmp);
    command(&mut h, Cmd::OpenScene(FILE.into()));
    let noted = h.state().doc.to_text();
    let noted = noted.replacen("name: \"d\"", "// about d\n        name: \"d\"", 1);
    written(&mut h, &tmp.path().join(FILE), &noted);
    assert_eq!(*h.state().doc.disk_text, *noted);
    let d = h.state().doc.scene.entities.len() - 1;
    command(&mut h, Cmd::Delete(vec![d]));
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    let root = &mut h.state_mut().doc.scene.entities[0];
    root.children.push(Entity::new("arm"));
    h.run_steps(3);
    let said = errors(&h);
    command(&mut h, Cmd::SaveAll);
    assert_eq!((read(&first), errors(&h)), (theirs, said + 1));
    assert!(last_error(&h).contains(&*first.to_string_lossy()));
    assert!(read(prefab_file).contains("arm"));
    assert!(!read(rows).contains("about d"));
    assert_eq!(lost(&h), 1);
    let unsaved = [first.display().to_string()];
    assert_eq!(h.state().unsaved(), unsaved);
    command(&mut h, Cmd::SaveAll);
    assert!(read(&first).contains("later") && !h.state().any_dirty());

    // Now it is the one under the prefab, and another one in a tab: each said.
    command(&mut h, Cmd::ExitPrefab);
    let under = refused(&mut h, &tmp);
    command(&mut h, Cmd::OpenScene(first.clone()));
    let behind = refused(&mut h, &tmp);
    command(&mut h, Cmd::OpenScene(FILE.into()));
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    let said = errors(&h);
    command(&mut h, Cmd::SaveAll);
    assert_eq!(read(rows), under, "the scene under the prefab");
    assert_eq!((read(&first), errors(&h)), (behind, said + 2));
    command(&mut h, Cmd::SaveAll);
    assert!(read(rows).contains("later") && read(&first).contains("later"));
    assert!(!h.state().any_dirty());

    // What it did write is checked, whatever became of the rest.
    command(&mut h, Cmd::ExitPrefab);
    let size = [1.0; 3];
    let (a, b) = ("nowhere".to_string(), "nowhere".to_string());
    let mut door = Entity::new("door");
    door.vis = Some(VisComponent::Portal {
        size,
        a,
        b,
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    h.state_mut().doc.scene.entities.push(door);
    h.run_steps(3);
    command(&mut h, Cmd::OpenScene(first.clone()));
    let theirs = refused(&mut h, &tmp);
    command(&mut h, Cmd::NewScene("third".into()));
    let checked = |h: &mut Harness<'static, App>, found: bool| {
        let start = std::time::Instant::now();
        loop {
            h.run_steps(1);
            let about = |r: &crate::panels::problems::Row| {
                r.file.as_deref() == Some(rows) && r.message.contains("nowhere")
            };
            let app = h.state();
            if !app.problems.running() && app.problems(0..999).iter().any(about) == found {
                return;
            }
            assert!(start.elapsed().as_secs() < 20, "found: {}", !found);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    checked(&mut h, false);
    command(&mut h, Cmd::SaveAll);
    assert_eq!(read(&first), theirs);
    assert!(read(rows).contains("nowhere"));
    checked(&mut h, true);
    drop(h);
    leave_temp_project(&repo);
}

/// "Save again to replace them" is true of a document with no edits too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_document_without_edits_is_saved_when_asked_again() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let on_disk = || std::fs::read_to_string(tmp.path().join(FILE)).unwrap();
    let theirs = refused(&mut h, &tmp);
    undo(&mut h);
    assert!(h.state().doc.dirty());
    let mine = h.state().doc.to_text();
    let before = h.state().log.counts();
    for (n, file) in [&theirs, &mine].into_iter().enumerate() {
        h.key_press_modifiers(Modifiers::COMMAND, Key::S);
        h.run_steps(5);
        assert_eq!((n, &on_disk()), (n, file));
        assert_eq!(h.state().log.counts(), (before.0, before.1 + 1));
    }
    drop(h);
    leave_temp_project(&repo);
}

/// No game is built while this is there: one that would be is seen by the
/// command in the Console ([`started`]).
struct NoCargo(Option<std::ffi::OsString>);

impl NoCargo {
    fn new(tmp: &tempfile::TempDir) -> NoCargo {
        let was = std::env::var_os("CARGO");
        // SAFETY: --ignored --test-threads=1 only.
        unsafe { std::env::set_var("CARGO", tmp.path().join("no-cargo")) };
        NoCargo(was)
    }
}

impl Drop for NoCargo {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe {
            match self.0.take() {
                Some(c) => std::env::set_var("CARGO", c),
                None => std::env::remove_var("CARGO"),
            }
        }
    }
}

fn started(h: &Harness<'static, App>) -> bool {
    let mut all = h.state().log.entries.iter();
    all.any(|e| e.text.starts_with("$ cargo"))
}

/// Play runs what is on the screen or nothing: not another program's text when
/// there is nothing to save, nor what the file had when a save fails.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_never_runs_what_is_not_shown() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let _cargo = NoCargo::new(&tmp);
    let file = tmp.path().join(FILE);
    let read = || std::fs::read_to_string(&file).unwrap();
    let mine = read();
    let not_played = |h: &mut Harness<'static, App>, why: &str, not: &str| {
        for _ in 0..2 {
            h.state_mut().log.dismiss_toasts();
            command(h, Cmd::TogglePlay);
            assert!(!started(h) && h.state().log.shows_error("not played"));
            let said = last_error(h);
            assert!(said.contains(why) && !said.contains(not), "{said}");
        }
    };
    // The edits it was refused over are undone.
    let theirs = refused(&mut h, &tmp);
    undo(&mut h);
    assert!(h.state().doc.dirty());
    not_played(&mut h, "File › Revert", "edits");
    assert_eq!(read(), theirs);
    // It said that a save replaces it.
    command(&mut h, Cmd::Save);
    assert_eq!(read(), h.state().doc.to_text());
    // It can not be read.
    let broken = format!("<<<<<<< ours\n{mine}");
    written(&mut h, &file, &broken);
    not_played(&mut h, "until it is corrected", "Revert");
    assert_eq!(read(), broken);
    written(&mut h, &file, &mine);

    // The file can not be written. (A folder: nobody can, on any system.)
    h.state_mut().play_choice.mode = Some(crate::play_game::PlayMode::Scene);
    h.state_mut().doc.scene.entities.push(Entity::new("more"));
    h.run_steps(3);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    not_played(&mut h, "cannot write", "another program");
    std::fs::remove_dir(&file).unwrap();
    command(&mut h, Cmd::TogglePlay);
    assert!(started(&h) && read().contains("more"));
    drop(h);
    leave_temp_project(&repo);
}

/// The game opens the scene that a prefab is edited over: that one is saved
/// first, or asked for, as what is in front is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_asks_the_scene_behind_a_prefab() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let _cargo = NoCargo::new(&tmp);
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    h.state_mut().has_game = true;
    h.state_mut().play_choice.mode = Some(crate::play_game::PlayMode::GameHere);
    let read = || std::fs::read_to_string(tmp.path().join(FILE)).unwrap();
    let theirs = refused(&mut h, &tmp);
    for edited in [true, false] {
        if !edited {
            undo(&mut h);
        }
        // (With the edits undone too: what is shown is not what the file has.)
        assert!(h.state().doc.dirty());
        command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
        assert!(h.state().doc.is_prefab());
        h.state_mut().log.dismiss_toasts();
        command(&mut h, Cmd::TogglePlay);
        assert!(!started(&h) && h.state().log.shows_error("not played"));
        assert_eq!(read(), theirs);
        command(&mut h, Cmd::ExitPrefab);
    }
    command(&mut h, Cmd::Save);
    h.state_mut().doc.scene.entities.push(Entity::new("more"));
    h.run_steps(3);
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    assert!(!read().contains("more"));
    h.state_mut().log.dismiss_toasts();
    command(&mut h, Cmd::TogglePlay);
    assert!(read().contains("more") && !h.state().log.shows_error("not played"));
    drop(h);
    leave_temp_project(&repo);
}

/// A prefab whose file is a variant since a moment ago, which the library has
/// not heard of: it is opened as what the file is, and no whole prefab is
/// written over it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_file_that_has_become_a_variant_is_not_edited_over() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let other = Prefab::new(with("other", new(&["leg"])));
    std::fs::write(tmp.path().join("prefabs/other.prefab.ron"), other.to_ron()).unwrap();
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    let file = tmp.path().join("prefabs/rows.prefab.ron");
    let variant = Prefab::variant(PrefabInstance::new("prefabs/other")).to_ron();
    let logical = || "prefabs/rows".to_string();
    for open in [true, false] {
        let edit = match open {
            true => Cmd::EditPrefab(logical()),
            false => Cmd::SavePrefab(logical()),
        };
        std::fs::write(&file, &variant).unwrap();
        h.state_mut().cmds.push(edit);
        let library = &h.state().lib.prefabs[&logical()];
        assert!(library.base.is_none(), "not heard of yet");
        h.run_steps(1);
        if open {
            assert!(h.state().doc.is_variant() && !h.state().doc.dirty());
        } else {
            assert!(!h.state().doc.is_prefab());
            let said = last_error(&h);
            assert!(said.contains("is a variant of `prefabs/other`"), "{said}");
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), variant);
        if open {
            command(&mut h, Cmd::ExitPrefab);
        }
        let whole = Prefab::new(with("rows", new(&["leg"]))).to_ron();
        written(&mut h, &file, &whole);
    }
    drop(h);
    leave_temp_project(&repo);
}

/// What saves on its way to something else never replaces another program's
/// text, however often it is asked for: Play, and going back from a prefab.
/// Neither happens then, and it is said; a save makes way.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_and_leaving_a_prefab_never_replace_a_refused_text() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let _cargo = NoCargo::new(&tmp);
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    let read = |path: &std::path::Path| std::fs::read_to_string(tmp.path().join(path)).unwrap();
    for in_prefab in [false, true] {
        if in_prefab {
            command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
        }
        let on_its_way = || match in_prefab {
            true => Cmd::ExitPrefab,
            false => Cmd::TogglePlay,
        };
        let path = h.state().doc.path.clone();
        for told in [false, true] {
            let theirs = refused(&mut h, &tmp);
            if told {
                // (Refused over the edits that are there.)
                let theirs = format!("{theirs}\n");
                written(&mut h, &tmp.path().join(&path), &theirs);
            }
            let theirs = read(&path);
            for _ in 0..3 {
                let said = errors(&h);
                h.state_mut().log.dismiss_toasts();
                command(&mut h, on_its_way());
                assert_eq!((read(&path), errors(&h)), (theirs.clone(), said + 1));
                assert!(h.state().log.shows_error("File › Save replaces them"));
                assert!(!started(&h) && h.state().doc.is_prefab() == in_prefab);
            }
            // It said that a save replaces it, and one does.
            command(&mut h, Cmd::Save);
            assert!(read(&path).contains("later") && !h.state().doc.dirty());
        }
        let last = h.state().doc.scene.entities[0].clone();
        h.state_mut().doc.scene.entities[0].tags = vec!["seen".into()];
        h.run_steps(3);
        assert!(h.state().doc.scene.entities[0] != last);
        command(&mut h, on_its_way());
        assert!(read(&path).contains("seen"), "nothing is held back");
        assert!(in_prefab || started(&h));
        h.state_mut().log.entries.clear();
    }
    assert!(!h.state().doc.is_prefab());
    drop(h);
    leave_temp_project(&repo);
}

/// A prefab that is unsaved for another program's text alone has nothing to
/// write on the way back: the scene is there again, and the text stays.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn leaving_a_prefab_with_nothing_of_its_own_leaves_the_other_text() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    let theirs = refused(&mut h, &tmp);
    // The edit made since goes too: nothing here is the person's.
    undo(&mut h);
    assert!(h.state().doc.dirty() && !h.state().doc.has_own_work());
    let file = tmp.path().join(&h.state().doc.path);
    let errors_before = errors(&h);
    command(&mut h, Cmd::ExitPrefab);
    assert!(!h.state().doc.is_prefab());
    assert_eq!(errors(&h), errors_before);
    assert_eq!(std::fs::read_to_string(file).unwrap(), theirs);
    drop(h);
    leave_temp_project(&repo);
}

/// Saved under another name, the scene leaves the refused text where it is,
/// and has nothing to do with it any more. No name is that of a file there is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scene_saved_as_another_leaves_the_refused_text() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    let read = |name: &str| {
        let file = tmp.path().join(format!("scenes/{name}.scene.ron"));
        std::fs::read_to_string(file).unwrap()
    };
    let theirs = refused(&mut h, &tmp);
    let said = errors(&h);
    command(&mut h, Cmd::SaveSceneAs("rows".into()));
    assert_eq!((read("rows"), errors(&h)), (theirs.clone(), said + 1));
    command(&mut h, Cmd::SaveSceneAs("more".into()));
    assert_eq!((read("rows"), errors(&h)), (theirs, said + 1));
    assert!(read("more").contains("later"));
    h.state_mut().doc.scene.entities.push(Entity::new("after"));
    h.run_steps(3);
    command(&mut h, Cmd::Save);
    assert!(read("more").contains("after"));
    assert_eq!(errors(&h), said + 1);
    drop(h);
    leave_temp_project(&repo);
}

/// A text that can not be read (one with the marks of a merge, say) is refused
/// as well, and no save replaces it, however often it is asked: it is mended or
/// deleted first. Nor does what makes a prefab or changes one from the scene
/// write over one.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_text_that_can_not_be_read_is_not_replaced_in_silence() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    let read = |path: &std::path::Path| std::fs::read_to_string(tmp.path().join(path)).unwrap();
    for in_prefab in [false, true] {
        if in_prefab {
            command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
        }
        let path = h.state().doc.path.clone();
        let was = read(&path);
        let theirs = format!("<<<<<<< ours\n{}", h.state().doc.to_text());
        let said = errors(&h);
        for _ in 0..2 {
            written(&mut h, &tmp.path().join(&path), &theirs);
            assert_eq!(errors(&h), said + 1, "once: {}", last_error(&h));
        }
        h.state_mut().doc.scene.entities[0].tags = vec!["seen".into()];
        h.run_steps(3);
        for again in 0..2 {
            command(&mut h, Cmd::Save);
            assert_eq!(
                (read(&path), errors(&h)),
                (theirs.clone(), said + 2 + again)
            );
            assert!(h.state().doc.dirty());
        }
        // Mended, a save goes.
        written(&mut h, &tmp.path().join(&path), &was);
        command(&mut h, Cmd::Save);
        assert!(read(&path).contains("seen") && !h.state().doc.dirty());
        assert_eq!(errors(&h), said + 3);
        // Broken and put back as it was, it is nobody else's.
        let mine = read(&path);
        for text in ["<<<<<<< ours", &mine] {
            written(&mut h, &tmp.path().join(&path), text);
        }
        h.state_mut().doc.scene.entities[0].tags = vec!["again".into()];
        h.run_steps(3);
        command(&mut h, Cmd::Save);
        assert!(read(&path).contains("again"));
        assert_eq!(errors(&h), said + 4);
    }
    command(&mut h, Cmd::ExitPrefab);
    let broken = std::path::Path::new("prefabs/broken.prefab.ron");
    written(&mut h, &tmp.path().join(broken), "<<<<<<< ours");
    let said = errors(&h);
    command(&mut h, Cmd::MakePrefab(vec![1], "broken".into()));
    assert_eq!((&*read(broken), errors(&h)), ("<<<<<<< ours", said + 1));
    assert!(h.state().doc.scene.entities[1].prefab.is_none());

    let rows = std::path::Path::new("prefabs/rows.prefab.ron");
    let mut inst = PrefabInstance::new("prefabs/rows");
    inst.overrides = vec![Override {
        target: "leg".into(),
        visible: Some(false),
        ..Default::default()
    }];
    h.state_mut().doc.scene.entities[1].prefab = Some(inst.clone());
    h.run_steps(3);
    let good = read(rows);
    written(&mut h, &tmp.path().join(rows), "<<<<<<< ours");
    let said = errors(&h);
    for (n, cmd) in [
        Cmd::SavePrefab("prefabs/rows".into()),
        Cmd::ApplyOverrides(vec![1]),
    ]
    .into_iter()
    .enumerate()
    {
        command(&mut h, cmd);
        assert_eq!((&*read(rows), errors(&h)), ("<<<<<<< ours", said + n + 1));
    }
    let kept = &h.state().doc.scene.entities[1].prefab;
    assert_eq!(kept.as_ref(), Some(&inst), "it has its overrides still");
    written(&mut h, &tmp.path().join(rows), &good);
    command(&mut h, Cmd::ApplyOverrides(vec![1]));
    assert!(read(rows).contains("visible: false"));
    assert_eq!(errors(&h), said + 2);
    drop(h);
    leave_temp_project(&repo);
}

/// A prefab whose file can not be read is not opened with the one the library
/// still has: a save, or going back, would replace the file in silence.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_that_can_not_be_read_is_not_edited_over() {
    let Some((mut h, tmp, repo)) = editor(tree()) else {
        return;
    };
    prefab(&mut h, &tmp, with("rows", new(&["leg"])));
    let file = tmp.path().join("prefabs/rows.prefab.ron");
    let good = std::fs::read_to_string(&file).unwrap();
    let broken = format!("<<<<<<< ours\n{good}");
    for leave in [Cmd::Save, Cmd::ExitPrefab] {
        written(&mut h, &file, &broken);
        let said = errors(&h);
        command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
        if h.state().doc.is_prefab() {
            let root = &mut h.state_mut().doc.scene.entities[0];
            root.children.push(Entity::new("arm"));
            h.run_steps(3);
            command(&mut h, leave);
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        assert!(errors(&h) > said, "and it is said");
        written(&mut h, &file, &good);
    }

    // Nor is it text at all: UTF-16, from a shell's redirect.
    // (With its mark, without which it is UTF-8 with zeros in it.)
    let wide = format!("\u{feff}{good}");
    let wide: Vec<u8> = wide.encode_utf16().flat_map(u16::to_le_bytes).collect();
    std::fs::write(&file, &wide).unwrap();
    let not = crate::app::prefab_text(&file).unwrap_err();
    assert!(not.contains("can not be read"), "{not}");
    let said = errors(&h);
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    assert!(!h.state().doc.is_prefab() && errors(&h) > said);
    assert_eq!(std::fs::read(&file).unwrap(), wide);
    written(&mut h, &file, &good);

    // From another prefab: that one stays open.
    let other = Prefab::new(with("other", new(&["leg"])));
    std::fs::write(tmp.path().join("prefabs/other.prefab.ron"), other.to_ron()).unwrap();
    written(&mut h, &file, &broken);
    command(&mut h, Cmd::EditPrefab("prefabs/other".into()));
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    assert_eq!(h.state().doc.title(), "prefabs/other");
    command(&mut h, Cmd::ExitPrefab);

    // One that changed this moment, before the editor heard of it, is opened as
    // it is now: a save would replace what is not shown.
    written(&mut h, &file, &good);
    let newer = Prefab::new(with("rows", new(&["leg", "theirs"])));
    std::fs::write(&file, newer.to_ron()).unwrap();
    command(&mut h, Cmd::EditPrefab("prefabs/rows".into()));
    written(&mut h, &file, &newer.to_ron());
    assert_eq!(h.state().doc.scene.entities[0], newer.root);
    drop(h);
    leave_temp_project(&repo);
}
