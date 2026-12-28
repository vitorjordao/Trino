//! The editor on a scene of ten thousand entities (issue #329): what a frame
//! does is counted, not timed, so a busy machine fails nothing. `#[ignore]`d
//! and run like [`crate::ui_tests`]; the times are in
//! [`crate::large_scene`].

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::{App, Cmd, Tally};
use crate::changes::tests::COMPARED;
use crate::large_scene::{LARGE, asked, editor, probe, settle};
use crate::panels::props::Choices;
use crate::ui_tests::{click, evidence, leave_temp_project};

/// What one frame did.
#[derive(Debug)]
struct Did {
    /// Items resolved again, rows of the Hierarchy laid out.
    tally: Tally,
    /// Items of the Scene view whose marks were made.
    marks: usize,
    /// Entities compared to find what changed.
    compared: usize,
    /// Bytes asked for.
    bytes: u64,
}

fn frame(h: &mut Harness<'static, App>, edit: impl FnOnce(&mut App)) -> Did {
    let (compared, bytes) = (COMPARED.get(), asked());
    edit(h.state_mut());
    h.step();
    Did {
        tally: h.state().tally,
        marks: h.state().scene_view.marks_made(),
        compared: COMPARED.get() - compared,
        bytes: asked() - bytes,
    }
}

/// The work of a frame is that of what is in sight and of what was edited.
/// The whole scene is resolved when it opens, and never again: idle, while
/// an entity is dragged (the first frame of it too, and the one that ends it),
/// after a value is typed, on undo and redo, and after a save. A still frame of ten thousand entities asks for the
/// bytes one of two thousand does; one that draws the scene again, for less
/// than a copy of it; and the scene is copied once it stopped changing, for
/// the thread of the budgets: not for the one that keeps the unsaved edits.
/// All of it in a level of four files too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_frame_does_the_work_of_the_edit_not_of_the_scene() {
    let mut still = Vec::new();
    for (n, files) in [(2_000, 1), (10_000, 1), (2_000, 4), (10_000, 4)] {
        let Some((mut h, _tmp, repo)) = editor(n, files) else {
            return;
        };
        h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
        h.run_steps(2);
        assert_eq!(h.state().doc.scene.parts.len(), files - 1);
        assert_eq!(h.state().doc.entities(), n);
        settle(&mut h);
        // What the budgets' thread is given on the frame that finds the scene
        // as it was in the one before.
        let given = asked();
        drop(h.state().doc.scene.clone());
        let given = asked() - given;
        let check = |what: &str, did: &Did, edited: usize, given: u64| {
            let said = format!("{what}, {n} entities in {files} file(s): {did:?}");
            assert_eq!(did.tally.resolved, edited, "{said}");
            assert!((10..=80).contains(&did.tally.rows), "{said}");
            // (Its collider and its pin.)
            assert!(did.marks <= 2, "{said}");
            // (The one the Inspector shows, or the one edited: against the
            // last frame, the last undo step and the saved file.)
            assert!(did.compared <= 8, "{said}");
            // (A copy of what ten thousand resolve to is three times this.)
            assert!(did.bytes < 5_000_000 + given, "{said}");
        };
        let mut idle = |what: &str, h: &mut Harness<'static, App>| {
            let did = frame(h, |_| ());
            check(what, &did, 0, 0);
            still.push(did.bytes);
        };
        idle("idle", &mut h);
        let path = probe(&h.state().doc.scene);
        h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
        settle(&mut h);
        idle("idle, one selected", &mut h);

        let shift = |a: &mut App, i: usize| {
            let e = a.doc.scene.get_mut(&path).unwrap();
            e.transform.pos[1] = 1.0 + i as f32 * 0.25;
        };
        let empty = egui::pos2(700.0, 8.0); // the menu bar's empty end
        h.drag_at(empty);
        h.step();
        // (Longer than a document remembers its revisions.)
        for i in 0..20 {
            check("a drag", &frame(&mut h, |a| shift(a, i)), 1, 0);
        }
        // The frame that ends it sends the copy for a crash. (One event, or
        // the harness draws more than one.)
        h.event(egui::Event::PointerButton {
            pos: empty,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        let edits = h.state().doc.edits;
        check("the end of a drag", &frame(&mut h, |a| shift(a, 30)), 1, 0);
        assert_eq!(h.state().doc.edits, edits + 1);
        h.remove_cursor();
        h.run_steps(3);
        for i in 40..44 {
            check("a value typed", &frame(&mut h, |a| shift(a, i)), 1, 0);
        }
        // (A command is done after the frame's resolve: seen on the next.)
        for cmd in [Cmd::Undo, Cmd::Undo, Cmd::Redo] {
            let before = h.state().doc.rev();
            h.state_mut().cmds.push(cmd);
            let two = [frame(&mut h, |_| ()), frame(&mut h, |_| ())];
            assert_ne!(h.state().doc.rev(), before);
            check("undo and redo", &two[0], 0, given);
            check("undo and redo", &two[1], 1, 0);
        }
        // The file saved is checked on a thread too, and read once here: the
        // watcher asks whether it is what was written.
        settle(&mut h);
        // (The one that has the probe, the last.)
        let file = h.state().doc.unsaved().pop().unwrap();
        h.state_mut().save_doc().unwrap();
        assert!(!h.state().doc.dirty());
        let file = std::fs::metadata(file).unwrap().len();
        assert!(h.state().problems.running());
        let from = std::time::Instant::now();
        while h.state().problems.running() {
            assert!(from.elapsed().as_secs() < 120, "the check never ends");
            check("after a save", &frame(&mut h, |_| ()), 0, file);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(h.state().problems.checked.is_some());
        check("checked", &frame(&mut h, |_| ()), 0, 0);
        h.state().autosave.as_ref().unwrap().wait();
        drop(h);
        leave_temp_project(&repo);
    }
    for still in still.chunks(4) {
        let [a, b, c, d] = still[..] else { panic!() };
        assert!(c < a + a / 4 && d < b + b / 4, "{still:?} bytes");
    }
}

/// The Hierarchy of a large scene lays out the rows in sight: it opens at the
/// top, goes to what is selected wherever it is, and by the wheel; a row
/// clicked is the one it says.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_long_hierarchy_goes_to_its_rows() {
    let Some((mut h, _tmp, repo)) = editor(2_000, 1) else {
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

/// The platform budgets of a large scene come from a thread once it stops
/// changing, and are the ones the frame would have made; while it changes,
/// the ones before stay.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_budgets_of_a_large_scene_come_when_it_is_still() {
    let Some((mut h, _tmp, repo)) = editor(600, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    let text = |b: &crate::budget::Budgets| format!("{b:?}");
    let come = |h: &mut Harness<'static, App>| {
        let content = h.state().content();
        for _ in 0..1_000 {
            if h.state().budgets.as_ref().is_some_and(|b| b.0 == content) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.step();
        }
        let a = h.state();
        let (of, budgets) = a.budgets.as_ref().expect("budgets");
        assert_eq!(*of, content);
        assert_eq!(text(budgets), text(&a.platform_budgets()));
        text(budgets)
    };
    let first = come(&mut h);
    for i in 0..5 {
        // (The camera looks away, a step at a time.)
        h.state_mut().doc.scene.environment_mut().camera.eye[0] += 100.0 * i as f32;
        h.step();
        assert_eq!(text(&h.state().budgets.as_ref().unwrap().1), first);
    }
    assert_ne!(come(&mut h), first);
    drop(h);
    leave_temp_project(&repo);
}

/// A panel drawn before a view can edit what the view shows a frame later:
/// the view is told of the content it has, not of the edit, or what it keeps
/// (the marks) would pass for up to date.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_view_is_told_of_the_content_it_shows() {
    let Some((mut h, _tmp, repo)) = editor(100, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(3);
    let a = h.state_mut();
    let shown = a.view_input().content;
    assert_eq!(shown, a.content());
    a.lib.materials.clear();
    a.doc.scene.entities[0].visible = false;
    a.doc.sync();
    assert_ne!(a.content(), shown);
    assert_eq!(a.view_input().content, shown);
    h.step();
    assert_eq!(h.state().view_input().content, h.state().content());
    drop(h);
    leave_temp_project(&repo);
}

/// What a reference field offers follows the scene, entities and blocks: one
/// renamed, one new, one gone.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_reference_offers_the_entities_there_are() {
    let Some((mut h, _tmp, repo)) = editor(500, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    let path = probe(&h.state().doc.scene);
    h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
    h.run_steps(3);
    let offers = |h: &mut Harness<'static, App>, name: &str| {
        h.run_steps(3);
        let choices = Choices {
            assets: Vec::new(),
            scene: &h.state().resolved,
            names: &h.state().names,
            prefab_root: None,
        };
        let has = |names: &[String]| names.iter().any(|n| n.ends_with(name));
        assert_eq!(choices.blocks("nothing").1.len(), 0);
        (has(choices.entities()), has(choices.blocks("patrol").1))
    };
    let (yes, no) = ((true, true), (false, false));
    let two = |h: &mut Harness<'static, App>| [offers(h, "/probe"), offers(h, "/scout")];
    assert_eq!(two(&mut h), [yes, no]);
    let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
    e.name = "scout".into();
    assert_eq!(two(&mut h), [no, yes]);
    h.state_mut().cmds.push(Cmd::Undo);
    assert_eq!(two(&mut h), [yes, no]);
    // Another block of the kind, off as it is, and none.
    let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
    let mut blocks: Vec<_> = e.blocks().cloned().collect();
    blocks.push(blocks[0].clone());
    blocks[1].enabled = false;
    e.set_blocks(blocks);
    assert_eq!(offers(&mut h, "/probe #2"), (false, true));
    let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
    e.set_blocks(Vec::new());
    assert_eq!(offers(&mut h, "/probe"), (true, false));
    h.state_mut().cmds.push(Cmd::Undo);
    assert_eq!(offers(&mut h, "/probe #2"), (false, true));
    h.state_mut().cmds.push(Cmd::Delete(path));
    assert_eq!(offers(&mut h, "/probe"), no);
    let new = trino_scene::Entity::new("lookout");
    h.state_mut().doc.scene.entities.push(new);
    assert_eq!(offers(&mut h, "lookout"), (true, false));
    drop(h);
    leave_temp_project(&repo);
}

/// What of the window the marks are in, clear of the text over the view.
const VIEW: [std::ops::Range<usize>; 2] = [350..1300, 130..640];

/// What the Scene view shows after each edit of a walk through a scene of 600
/// entities, with the marks kept as a picture or drawn on every frame.
fn walk(kept: bool) -> Option<Vec<Vec<u8>>> {
    let (mut h, _tmp, repo) = editor(600, 1)?;
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    let over = if kept { 0 } else { usize::MAX };
    h.state_mut().scene_view.keep_marks(over);
    settle(&mut h);
    let mut shown = Vec::new();
    for (what, _, edit) in STEPS {
        edit(&mut h);
        h.run_steps(3);
        settle(&mut h);
        let made = h.state().scene_view.marks_made();
        if kept {
            assert!(made <= 200, "{what}: the marks of {made} items made");
        } else {
            assert!(made >= 1_000, "{what}: the marks of {made} items made");
        }
        let how = if kept { "kept" } else { "live" };
        evidence(
            &mut h,
            &format!("marks-{}-{how}.png", what.replace(' ', "-")),
        );
        let image = h.render().expect("a rendered frame");
        let (width, [x, y]) = (image.width() as usize, VIEW);
        let rows = y.map(|y| 4 * (y * width + x.start)..4 * (y * width + x.end));
        shown.push(rows.flat_map(|r| image.as_raw()[r].to_vec()).collect());
    }
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);
    leave_temp_project(&repo);
    Some(shown)
}

fn entity<'a>(h: &'a mut Harness<'static, App>) -> &'a mut trino_scene::Entity {
    h.state_mut().doc.scene.get_mut(&[0, 20]).unwrap()
}

fn push(h: &mut Harness<'static, App>, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
}

/// Move the pointer to a pin, of an entity no other step touches.
fn to_a_pin(h: &mut Harness<'static, App>) {
    for y in (180..620).step_by(16) {
        for x in (400..1250).step_by(16) {
            h.hover_at(egui::pos2(x as f32, y as f32));
            h.step();
            let app = h.state();
            let over = app.scene_view.hovered().filter(|p| p[0] > 1);
            let over = over.and_then(|p| app.doc.scene.get(p));
            if over.is_some_and(|e| e.model.is_none()) {
                return;
            }
        }
    }
    panic!("no pin in the view");
}

/// Each edit, and how many pixels may differ after it. The marks of what is
/// selected, and the name of what is under the pointer, are drawn over the
/// picture, not in their turn: a pin that was behind another is before it.
#[expect(clippy::type_complexity)]
const STEPS: [(&str, usize, fn(&mut Harness<'static, App>)); 19] = [
    ("still", 0, |_| ()),
    ("one selected", 60, |h| {
        push(h, Cmd::Select(Some(vec![0, 20])))
    }),
    ("moved", 60, |h| entity(h).transform.pos = [4.0, 1.0, 2.0]),
    ("moved more", 150, |h| {
        entity(h).transform.pos = [5.0, 2.0, 2.0]
    }),
    ("nothing selected", 150, |h| push(h, Cmd::Select(None))),
    ("one hidden", 0, |h| entity(h).visible = false),
    ("undone", 0, |h| push(h, Cmd::Undo)),
    // (As a file saved by another program does: nothing is selected.)
    ("moved unselected", 150, |h| {
        entity(h).transform.pos = [8.0, 1.0, 3.0]
    }),
    ("undone too", 150, |h| push(h, Cmd::Undo)),
    ("the pointer over a pin", 250, to_a_pin),
    ("one hidden meanwhile", 250, |h| entity(h).visible = false),
    ("the pointer gone", 0, |h| {
        h.hover_at(egui::pos2(700.0, 8.0))
    }),
    ("undone again", 0, |h| push(h, Cmd::Undo)),
    ("a group selected", 700, |h| {
        push(h, Cmd::Select(Some(vec![1])))
    }),
    ("the group moved", 700, |h| {
        let scene = &mut h.state_mut().doc.scene;
        scene.get_mut(&[1]).unwrap().transform.pos[1] = 1.5
    }),
    ("all selected", 700, |h| push(h, Cmd::SelectAll)),
    ("one deleted", 0, |h| push(h, Cmd::Delete(vec![2]))),
    ("back", 0, |h| push(h, Cmd::Undo)),
    ("from elsewhere", 0, |h| {
        let cam = &mut h.state_mut().scene_view.cam;
        cam.orbit(egui::vec2(60.0, 25.0))
    }),
];

/// How many pixels differ, more than rounding does.
fn differing(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    let far = |(a, b): (&u8, &u8)| a.abs_diff(*b) > 6;
    let pixels = a.chunks(4).zip(b.chunks(4));
    pixels.filter(|(a, b)| a.iter().zip(*b).any(far)).count()
}

/// The marks of a large scene, kept as a picture, look as they do drawn on
/// every frame: still, with one selected and moved, a group of them, one
/// hidden, one gone and back, one under the pointer, and from elsewhere.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn marks_kept_as_a_picture_look_the_same() {
    let (Some(kept), Some(live)) = (walk(true), walk(false)) else {
        return;
    };
    let mut wrong = Vec::new();
    for (i, (what, may, _)) in STEPS.iter().enumerate() {
        let off = differing(&kept[i], &live[i]);
        println!("{what}: {off} pixels differ");
        if off > *may {
            wrong.push(format!("{what}: {off} pixels differ, not {may}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // Each of the edits shows, and so would a picture that missed it.
    for i in [2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16, 17, 18] {
        let (may, moved) = (STEPS[i].1, differing(&live[i - 1], &live[i]));
        println!("{}: changes {moved} pixels", STEPS[i].0);
        assert!(moved > may, "{}: {moved} pixels", STEPS[i].0);
    }
}
