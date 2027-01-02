//! The editor on a scene of ten thousand entities (issue #329): what a frame
//! does is counted, so a busy machine fails nothing; what no counter sees, by
//! the work of the thread against that of the same frame of a small scene.
//! `#[ignore]`d and run like [`crate::ui_tests`]; the times are in
//! [`crate::large_scene`].

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_scene::{ParticlesComponent, tally};

use crate::app::{App, Cmd, Tab, Tally};
use crate::dress::WALKED;
use crate::large_scene::{
    LARGE, asked, at_the_probe, busy, carry, editor, made, probe, settle, under_one_root,
};
use crate::panels::pickers::{Choices, List};
use crate::tools::{Look, Pivot};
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
    /// Entities gone through by a walk over the scene.
    visited: usize,
    /// Bytes asked for.
    bytes: u64,
}

fn frame(h: &mut Harness<'static, App>, edit: impl FnOnce(&mut App)) -> Did {
    frame_of(h, |h| edit(h.state_mut()))
}

/// [`frame`], what comes before it done to the window (one event at most:
/// each has a frame).
fn frame_of(h: &mut Harness<'static, App>, before: impl FnOnce(&mut Harness<'static, App>)) -> Did {
    let (compared, visited, bytes) = (tally::compared(), tally::visited(), asked());
    before(h);
    h.step();
    Did {
        tally: h.state().tally,
        marks: h.state().scene_view.marks_made(),
        compared: tally::compared() - compared,
        visited: tally::visited() - visited,
        bytes: asked() - bytes,
    }
}

/// Take the Move tool by its middle, `mid`, and move it once per frame, for
/// longer than a document remembers its revisions; `each` is told what every
/// frame did, and how many moves it has seen: the tool moves things after the
/// scene is resolved, so the first has seen none. The button stays down.
fn drag(h: &mut Harness<'static, App>, mid: egui::Pos2, mut each: impl FnMut(&Did, usize)) {
    h.hover_at(mid);
    h.run_steps(2);
    let path = probe(&h.state().doc.scene);
    let place = |h: &Harness<'static, App>| {
        let e = h.state().doc.scene.get(&path);
        e.unwrap().transform.pos
    };
    let from = place(h);
    h.drag_at(mid);
    h.step();
    for i in 1..=20 {
        let to = mid + egui::vec2(6.0, 4.0) * i as f32;
        each(&frame_of(h, |h| h.hover_at(to)), usize::from(i > 1));
    }
    assert!(h.state().scene_view.tools.dragging());
    assert_ne!(place(h), from);
}

/// Let the button go: one event, where the harness would send two.
fn let_go(h: &mut Harness<'static, App>) -> Did {
    let pos = h.ctx.pointer_latest_pos().unwrap();
    frame_of(h, |h| {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        })
    })
}

/// The work of a frame is that of what is in sight and of what was edited.
/// The whole scene is resolved when it opens, and never again: idle, while
/// the Move tool drags an entity, or five, or one there is a warning about
/// (the first frame of it too, and the one that ends it), after a value is
/// typed, on undo and redo, and after a save. No walk goes over the scene, and
/// no entity is compared but those. A still frame of ten thousand entities
/// asks for the bytes one of two thousand does; one that draws the scene
/// again, for less than a copy of it; and the scene is copied once it stopped
/// changing, for the thread of the budgets: not for the one that keeps the
/// unsaved edits.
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
            let selected = if what.contains("five") { 5 } else { 1 };
            let said = format!("{what}, {n} entities in {files} file(s): {did:?}");
            assert_eq!(did.tally.resolved, edited, "{said}");
            assert!((10..=80).contains(&did.tally.rows), "{said}");
            // (Its collider, its pin and its box.)
            assert!(did.marks <= 3 * edited.max(selected), "{said}");
            // (The one the Inspector shows, and those edited: when they are,
            // against the last frame, the last undo step and the saved file.)
            assert!(did.compared <= 8 + 8 * edited.max(selected), "{said}");
            assert_eq!(did.visited, 0, "{said}");
            // (A copy of what ten thousand resolve to is three times this.)
            assert!(did.bytes < 5_000_000 + given, "{said}");
        };
        let mut idle = |what: &str, h: &mut Harness<'static, App>| {
            let did = frame(h, |_| ());
            check(what, &did, 0, 0);
            still.push(did.bytes);
        };
        idle("idle", &mut h);
        let mid = at_the_probe(&mut h);
        let path = probe(&h.state().doc.scene);
        idle("idle, one selected", &mut h);

        drag(&mut h, mid, |did, moved| check("a drag", did, moved, 0));
        // The frame that ends it sends the copy for a crash.
        let edits = h.state().doc.edits;
        check("the end of a drag", &let_go(&mut h), 1, 0);
        assert_eq!(h.state().doc.edits, edits + 1);
        h.remove_cursor();
        h.run_steps(3);
        let shift = |a: &mut App, i: usize| {
            let mut e = a.doc.scene.own(&path).unwrap();
            e.transform.pos[1] = 1.0 + i as f32 * 0.25;
        };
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
        // Five, the probe the first of them: the one the tool is on.
        let mid = at_the_probe(&mut h);
        let (at, group) = path.split_last().unwrap();
        let five = (at - 4..=*at).rev().map(|i| [group, &[i]].concat());
        h.state_mut().cmds.push(Cmd::SelectMany(five.collect()));
        settle(&mut h);
        drag(&mut h, mid, |did, moved| {
            check("a drag of five", did, 5 * moved, 0)
        });
        check("the end of a drag of five", &let_go(&mut h), 5, 0);
        // One with a material that is not there, and a new entity among them:
        // what is wrong is said once, and what is new compared once.
        let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
        e.model = Some(trino_scene::ModelComponent::new("models/crate"));
        e.model.as_mut().unwrap().material = Some("materials/none".into());
        let new = trino_scene::Entity::new("new");
        h.state_mut().doc.scene.entities.push(new);
        let mid = at_the_probe(&mut h);
        assert_eq!(h.state().resolved.warnings.len(), 1);
        drag(&mut h, mid, |did, moved| {
            check("a drag of a warned one", did, moved, 0)
        });
        check("the end of its drag", &let_go(&mut h), 1, 0);
        h.remove_cursor();
        // The file saved is checked on a thread too, and read once here: the
        // watcher asks whether it is what was written.
        settle(&mut h);
        // (The one that has the probe, the last.)
        let file = h.state().doc.unsaved().pop().unwrap();
        h.state_mut().save_doc(crate::doc::Saving::Asked).unwrap();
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

/// With a root of a level edited and not saved, or gone to another file, a
/// drag of another root goes over no scene: whether the two are only another
/// order of the files' roots is told from what changed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drag_beside_an_unsaved_root_goes_over_no_scene() {
    let Some((mut h, _tmp, repo)) = editor(10_000, 4) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    settle(&mut h);
    // (The last of the roots is edited, the first dragged: the order in which
    // the files are gone through meets the edit last.)
    let last = h.state().doc.scene.entities.len() - 1;
    let held = 1 + h.state().doc.scene.entities[0].children.len();
    let empty = egui::pos2(700.0, 8.0); // the menu bar's empty end
    let drag = |h: &mut Harness<'static, App>, what: &str| {
        assert!(h.state().doc.dirty());
        h.state_mut().cmds.push(Cmd::Select(Some(vec![0])));
        // (Still, too: a view that moves has its marks made anew.)
        settle(h);
        h.drag_at(empty);
        h.step();
        for i in 1..6 {
            let did = frame(h, |a| {
                let mut root = a.doc.scene.own(&[0]).unwrap();
                root.transform.pos[1] += 0.1 * i as f32;
            });
            let said = format!("{what}: {did:?}");
            assert_eq!(did.tally.resolved, held, "{said}");
            assert_eq!(did.visited, 0, "{said}");
            assert!(did.compared <= 16, "{said}");
            assert!(did.bytes < 6_000_000, "{said}");
        }
        let_go(h);
        made(h);
    };
    h.state_mut().doc.scene.own(&[last]).unwrap().transform.pos[1] = 1.0;
    h.run_steps(3);
    drag(&mut h, "one root edited");
    let whose = h.state().doc.scene.entities[0].part;
    let other = vec![vec![last]];
    h.state_mut()
        .cmds
        .push(Cmd::MoveToFile(other, whose.into()));
    h.run_steps(3);
    assert_eq!(h.state().doc.unsaved().len(), 2);
    drag(&mut h, "one root in another file");
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);
    leave_temp_project(&repo);
}

/// With thousands selected and a part among them (issue #334), a still frame
/// goes through none of them, and asks for little more than without the part.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_part_among_thousands_selected_leaves_a_frame_still() {
    let n = 10_000;
    let Some((mut h, _tmp, repo)) = editor(n, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    let root = trino_scene::Entity::new("lamp");
    let mut lamp = trino_scene::Entity::new("lamp");
    lamp.prefab = Some(trino_scene::PrefabInstance::new("prefabs/lamp"));
    let app = h.state_mut();
    app.lib
        .insert_prefab("prefabs/lamp", trino_scene::Prefab::new(root));
    app.doc.scene.entities.push(lamp);
    settle(&mut h);
    let last = h.state().doc.scene.entities.len() - 1;
    let mut all = Vec::new();
    let mut under = vec![vec![]];
    while let Some(at) = under.pop() {
        let list = match at.is_empty() {
            true => &h.state().doc.scene.entities,
            false => &h.state().doc.scene.get(&at).unwrap().children,
        };
        for i in 0..list.len() {
            under.push([&at[..], &[i]].concat());
            all.push([&at[..], &[i]].concat());
        }
    }
    assert!(all.len() > n);
    let part = vec![last, crate::parts::PARTS];
    let still = |h: &mut Harness<'static, App>, paths: Vec<Vec<usize>>| {
        h.state_mut().doc.select_many(paths);
        settle(h);
        made(h);
        // (The least of a few: the thumbnails and the like come when they do.)
        let all = (0..5).map(|_| frame(h, |_| ()));
        all.min_by_key(|did| (did.visited, did.bytes)).unwrap()
    };
    let without = still(&mut h, all.clone());
    let with = still(&mut h, [vec![part.clone()], all].concat());
    assert_eq!(h.state().doc.sel.active(), Some(&part));
    assert_eq!(with.visited, 0, "{with:?}");
    let more = with.bytes.saturating_sub(without.bytes);
    assert!(more < 300_000, "{more}: {without:?} {with:?}");
    drop(h);
    leave_temp_project(&repo);
}

/// A level is often one entity that holds the rest. Selected, it costs a still
/// frame nothing; dragged, everything is resolved, for all of it moves, and
/// it alone is compared.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_root_that_holds_the_level_is_one_entity() {
    let n = 10_000;
    let Some((mut h, _tmp, repo)) = editor(n, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    under_one_root(&mut h);
    made(&mut h);
    let check = |what: &str, did: &Did, edited: usize, bytes: u64| {
        let said = format!("{what}: {did:?}");
        assert_eq!(did.tally.resolved, edited, "{said}");
        assert!((10..=80).contains(&did.tally.rows), "{said}");
        assert!(did.compared <= 16 && did.visited == 0, "{said}");
        assert!(did.bytes < bytes, "{said}");
    };
    check("idle", &frame(&mut h, |_| ()), 0, 6_000_000);
    let empty = egui::pos2(700.0, 8.0); // the menu bar's empty end
    h.drag_at(empty);
    h.step();
    for i in 1..20 {
        let did = frame(&mut h, |a| {
            let mut root = a.doc.scene.own(&[0]).unwrap();
            root.transform.pos[1] = 0.1 * i as f32;
        });
        check("a drag", &did, n + 1, 60_000_000);
    }
    // (All the marks are painted again, once: then it is still.)
    check("the end of the drag", &let_go(&mut h), 0, 200_000_000);
    made(&mut h);
    check("idle again", &frame(&mut h, |_| ()), 0, 6_000_000);
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);
    leave_temp_project(&repo);
}

/// What no counter sees (work done for each item the scene resolves to) takes
/// time: a still frame of ten thousand entities takes under twice what one of
/// two thousand does, and one with an edit under three times. (An edit goes
/// over what the scene resolves to: 2.1 and 3.9 ms on a PC. Work that took a
/// microsecond more for each entity would be over.) By the clock of the thread
/// and the least of many frames, with six rounds to show it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_frame_takes_about_as_long_with_five_times_the_entities() {
    let Some((mut h, tmp, repo)) = editor(10_000, 1) else {
        return;
    };
    let small = "scenes/small.scene.ron";
    let text = crate::large_scene::level(2_000).to_ron();
    std::fs::write(tmp.path().join(small), text).unwrap();
    let files = [small, LARGE];
    let mut least = [[f64::MAX; 2]; 2];
    for round in 1..=6 {
        for (file, least) in files.into_iter().zip(&mut least) {
            h.state_mut().cmds.push(Cmd::OpenScene(file.into()));
            h.run_steps(2);
            at_the_probe(&mut h);
            let path = probe(&h.state().doc.scene);
            let mut frame = |edit: &dyn Fn(&mut App)| {
                let from = busy();
                edit(h.state_mut());
                h.step();
                (busy() - from).as_secs_f64() * 1e3
            };
            // From 1: an edit that leaves the entity where it was is none, and
            // the least of the frames would be that one.
            for i in 1..=40 {
                least[0] = least[0].min(frame(&|_| ()));
                let edit = |a: &mut App| {
                    let mut e = a.doc.scene.own(&path).unwrap();
                    e.transform.pos[1] = 0.1 * i as f32;
                };
                least[1] = least[1].min(frame(&edit));
            }
        }
        println!("{round}: {least:.2?} ms, still and edited");
        let [small, large] = least;
        if large[0] < small[0] * 2.0 && large[1] < small[1] * 3.0 {
            drop(h);
            leave_temp_project(&repo);
            return;
        }
    }
    panic!("a frame of 2,000 entities and of 10,000, still and edited: {least:.2?} ms");
}

/// An effect that waits for the game, and one the project does not have, show
/// nothing: with one in it, a large scene is as still as without (issue #339).
/// The views draw no picture and ask for no frame.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_effect_that_shows_nothing_leaves_the_scene_still() {
    let Some((mut h, _tmp, repo)) = editor(10_000, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    let waits = ParticlesComponent {
        playing: false,
        ..ParticlesComponent::new("particles/campfire")
    };
    let none = ParticlesComponent::new("particles/none");
    let plays = ParticlesComponent::new("particles/campfire");
    let mut frames = Vec::new();
    for tab in [Tab::Scene, Tab::Game] {
        h.state_mut().cmds.push(Cmd::FocusTab(tab));
        for (what, effect) in [
            ("no effect", None),
            ("one that waits", Some(&waits)),
            ("one that is not there", Some(&none)),
            ("one that plays", Some(&plays)),
            ("no effect again", None),
        ] {
            h.state_mut().doc.scene.entities[0].particles = effect.cloned();
            settle(&mut h);
            let asks = |h: &Harness<'static, App>| {
                let views = h.output().viewport_output.values();
                views.map(|v| v.repaint_delay).min().unwrap().is_zero()
            };
            // (The Game view's numbers come from threads.)
            let since = std::time::Instant::now();
            while effect != Some(&plays) && asks(&h) && since.elapsed().as_secs() < 20 {
                settle(&mut h);
            }
            let view = |h: &Harness<'static, App>| match tab {
                Tab::Game => h.state().game_view.stats.renders,
                _ => h.state().scene_view.stats.renders,
            };
            let (before, mut asked, mut least) = (view(&h), 0, f64::MAX);
            for _ in 0..20 {
                let from = busy();
                h.step();
                least = least.min((busy() - from).as_secs_f64() * 1e3);
                asked += usize::from(asks(&h));
            }
            let drawn = view(&h) - before;
            println!("{tab:?}, {what}: {drawn} pictures, {asked} asked for, {least:.2} ms");
            frames.push((tab, what, drawn, asked));
        }
    }
    for (tab, what, drawn, asked) in frames {
        // (A thread that ends asks for a frame, whatever is in the scene.)
        let (want, asks) = match what {
            "one that plays" => (20, 20..=20),
            _ => (0, 0..=4),
        };
        assert_eq!(drawn, want, "{tab:?}, {what}");
        assert!(asks.contains(&asked), "{tab:?}, {what}: {asked} asked for");
    }
    h.state().autosave.as_ref().unwrap().wait();
    drop(h);
    leave_temp_project(&repo);
}

/// The Scene view's tools do the work of what is selected, or of what is under
/// the pointer: the pivot at the selection's center, a drag of the Move tool
/// (free, over surfaces, by a vertex), the views without faces, the list of
/// the blocks a reference can be, and a material carried over the models. A
/// drag that lands on things goes through the scene once, as it begins to.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_tools_do_the_work_of_what_they_touch() {
    let mut still = Vec::new();
    let check = |what: &str, did: &Did, edited: usize| {
        let said = format!("{what}: {did:?}");
        assert!(did.tally.resolved <= edited, "{said}");
        assert!((10..=80).contains(&did.tally.rows), "{said}");
        assert!(did.marks <= 3 && did.compared <= 16, "{said}");
        assert_eq!(did.visited, 0, "{said}");
        assert!(did.bytes < 6_000_000, "{said}");
    };
    for n in [2_000, 10_000] {
        let Some((mut h, _tmp, repo)) = editor(n, 1) else {
            return;
        };
        h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
        h.run_steps(2);
        let mid = at_the_probe(&mut h);
        let path = probe(&h.state().doc.scene);
        let work = |h: &Harness<'static, App>| h.state().scene_view.tools.work;

        h.state_mut().scene_view.tools.pivot = Pivot::Center;
        made(&mut h);
        let before = work(&h);
        for i in 0..5 {
            let did = frame(&mut h, |a| {
                let e = a.doc.scene.get_mut(&path).unwrap();
                e.transform.pos[1] = 0.1 * (i + 1) as f32;
            });
            check("the pivot at the center", &did, 1);
            assert_eq!(did.tally.resolved, 1);
        }
        assert_eq!(work(&h).gathered - before.gathered, 5, "itself, each time");
        h.state_mut().scene_view.tools.pivot = Pivot::Active;

        for (what, vertex, surface) in [
            ("free", false, false),
            ("over surfaces", false, true),
            ("by a vertex", true, false),
        ] {
            let tools = &mut h.state_mut().scene_view.tools;
            (tools.vertex, tools.surface) = (vertex, surface);
            let mid = at_the_probe(&mut h);
            h.hover_at(mid);
            h.run_steps(2);
            let (before, from) = (work(&h), h.state().doc.scene.clone());
            h.drag_at(mid);
            h.step();
            for i in 1..12 {
                h.hover_at(mid + egui::vec2(9.0, 5.0) * i as f32);
                check(what, &frame(&mut h, |_| ()), 1);
            }
            assert!(h.state().scene_view.tools.dragging(), "{what}");
            assert!(h.state().doc.scene != from, "{what}: it moved");
            let did = work(&h);
            // What it can land on is gone through once, all of the drag.
            let all = if vertex || surface { n } else { 0 };
            let gathered = did.gathered - before.gathered;
            assert!((all..=all + 1).contains(&gathered), "{what}: {did:?}");
            // (A model has twelve triangles.)
            let near = did.triangles + did.vertices - before.triangles - before.vertices;
            assert!(near <= 11 * 100, "{what}: {before:?}, {did:?}");
            h.drop_at(mid);
            h.run_steps(3);
        }
        for look in [Look::Wireframe, Look::Colliders] {
            h.state_mut().scene_view.tools.look = look;
            settle(&mut h);
            for i in 0..3 {
                h.hover_at(mid + egui::vec2(20.0, 7.0) * i as f32);
                let did = frame(&mut h, |_| ());
                check(look.label(), &did, 0);
                still.push(did.bytes);
            }
        }
        h.state_mut().scene_view.tools.look = Look::Shaded;
        settle(&mut h);
        click(&mut h, "Prop post");
        for _ in 0..3 {
            let did = frame(&mut h, |_| ());
            check("the list of the blocks open", &did, 0);
            still.push(did.bytes);
        }
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        WALKED.set(0);
        for i in 0..12 {
            let to = mid + egui::vec2(20.0, 7.0) * i as f32;
            carry(&mut h, "materials/none", to);
            check("a material carried", &frame(&mut h, |_| ()), 0);
        }
        // (The ones the pointer went over.)
        assert!((1..=4).contains(&WALKED.get()), "{} meshes", WALKED.get());
        h.state().autosave.as_ref().unwrap().wait();
        drop(h);
        leave_temp_project(&repo);
    }
    // No more is taken with five times the entities.
    let (few, many) = still.split_at(still.len() / 2);
    let more = |(a, b): (&u64, &u64)| *b > a + a / 4;
    assert!(!few.iter().zip(many).any(more), "{still:?} bytes");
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
    let selected = doc.scene.get(doc.sel.active().unwrap()).unwrap();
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
        let content = h.state().budget_key();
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
    // To a small scene, whose budgets are made in the frame, and back: they
    // are never shown for the large one.
    h.state_mut().save_doc(crate::doc::Saving::Asked).unwrap();
    let small = "scenes/interior.scene.ron";
    h.state_mut().cmds.push(Cmd::OpenScene(small.into()));
    h.run_steps(3);
    let shown = |h: &Harness<'static, App>| h.state().budgets.as_ref().map(|b| text(&b.1));
    let of_the_small = shown(&h);
    assert_eq!(of_the_small, Some(text(&h.state().platform_budgets())));
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.step();
    for _ in 0..4 {
        h.step();
        assert_eq!(h.state().doc.scene.name, "large");
        assert_ne!(shown(&h), of_the_small);
    }
    come(&mut h);
    drop(h);
    leave_temp_project(&repo);
}

/// A master that changes with no change to the scene has the budgets' manifest
/// read again, once, and the budgets made with it (issue #373).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_changed_master_rereads_the_budgets_manifest() {
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = crate::ui_tests::temp_project_app(size) else {
        return;
    };
    h.run_steps(30);
    assert!(h.state().manifest_is_current());
    let content = h.state().content();
    h.state_mut().sources_changed();
    h.step();
    assert!(h.state().manifest_is_current());
    assert_eq!(h.state().content(), content, "the scene is as it was");
    assert_eq!(h.state().tally.budgets, 1);
    // (The tally is of the frame.)
    h.step();
    assert_eq!(h.state().tally.budgets, 0);
    drop(h);
    leave_temp_project(&repo);
}

/// With a decal in the scene the budgets cut meshes for every platform: never
/// in the frame, even for a small scene (issue #373).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_budgets_of_a_scene_with_a_decal_come_from_a_thread() {
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = crate::ui_tests::temp_project_app(size) else {
        return;
    };
    h.state_mut()
        .cmds
        .push(Cmd::OpenScene("scenes/selftest-decals.scene.ron".into()));
    h.run_steps(30);
    for i in 0..5 {
        let eye = &mut h.state_mut().doc.scene.environment_mut().camera.eye;
        eye[0] += 0.01 * (i + 1) as f32;
        h.step();
        assert_eq!(h.state().tally.budgets, 0, "made in the frame");
    }
    for _ in 0..1_000 {
        if h.state().all_made(true) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.step();
    }
    assert!(h.state().all_made(true), "the budgets never came");
    drop(h);
    leave_temp_project(&repo);
}

/// A painted scene's budgets make copies and masks: never in the frame, and
/// made again when a paint file is written (issue #372).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_budgets_of_a_painted_scene_follow_its_files() {
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = crate::ui_tests::temp_project_app(size) else {
        return;
    };
    h.state_mut()
        .cmds
        .push(Cmd::OpenScene("scenes/selftest-paint.scene.ron".into()));
    h.run_steps(30);
    for i in 0..5 {
        let eye = &mut h.state_mut().doc.scene.environment_mut().camera.eye;
        eye[0] += 0.01 * (i + 1) as f32;
        h.step();
        assert_eq!(h.state().tally.budgets, 0, "made in the frame");
    }
    let come = |h: &mut Harness<'static, App>| {
        for _ in 0..1_000 {
            if h.state().all_made(true) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.step();
        }
        panic!("the budgets never came");
    };
    come(&mut h);
    h.state_mut().side_files_changed();
    assert!(
        !h.state().all_made(true),
        "a paint file changes the budgets"
    );
    come(&mut h);
    drop(h);
    leave_temp_project(&repo);
}

/// The threads of a large scene are given the library itself, not a copy: a
/// project of many prefabs and materials adds nothing to the frame that finds
/// the scene still, with and without something selected.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_thread_is_given_the_library_not_a_copy_of_it() {
    let Some((mut h, _tmp, repo)) = editor(600, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    // A prefab larger than all of the scene, which the scene has not.
    let mut root = trino_scene::Entity::new("big");
    let part = |i| trino_scene::Entity::new(format!("part {i}"));
    root.children = (0..20_000).map(part).collect();
    let big = trino_scene::Prefab::new(root);
    h.state_mut().lib.insert_prefab("prefabs/big", big);
    made(&mut h);
    let copy = asked();
    drop(trino_scene::Library::clone(&h.state().lib));
    let copy = asked() - copy;
    for selected in [false, true] {
        if selected {
            at_the_probe(&mut h);
            made(&mut h);
        }
        let started = h.state().budgets.as_ref().map(|b| b.0);
        let first = frame(&mut h, |a| {
            a.doc.scene.environment_mut().camera.eye[0] += 1.0;
        });
        let mut most = first.bytes;
        for _ in 0..5 {
            most = most.max(frame(&mut h, |_| ()).bytes);
        }
        made(&mut h);
        assert_ne!(h.state().budgets.as_ref().map(|b| b.0), started);
        println!("selected: {selected}: {most} bytes of a library of {copy}");
        assert!(most < copy / 2, "{most} bytes, the library is {copy}");
    }
    h.state().autosave.as_ref().unwrap().wait();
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

/// An edit in the Inspector of twenty selected is the work of twenty, and with
/// them selected a frame, or a reference that opens, is none (issue #330).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_edit_of_a_selection_does_the_work_of_the_selection() {
    let Some((mut h, _tmp, repo)) = editor(2_000, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(6);
    let mut twenty = vec![probe(&h.state().doc.scene)];
    twenty.extend((1..20).map(|i| vec![i, 7]));
    h.state_mut().doc.select_many(twenty.clone());
    settle(&mut h);
    let nothing = |did: &Did| {
        let work = (did.tally.resolved, did.compared, did.visited);
        // (The entity shown is compared with what it was.)
        assert!(work.0 == 0 && work.1 < 8 && work.2 == 0, "{did:?}");
    };
    nothing(&frame(&mut h, |_| ()));
    let y = |h: &Harness<'static, App>| -> Vec<f32> {
        let e = |p: &Vec<usize>| h.state().doc.scene.get(p).unwrap().transform.pos[1];
        twenty.iter().map(e).collect()
    };
    let mid = h.get_by_label("Position Y").rect().center();
    h.hover_at(mid);
    h.run_steps(2);
    h.drag_at(mid);
    h.step();
    for i in 1..12 {
        let to = mid + egui::vec2(5.0 * i as f32, 0.0);
        let did = frame_of(&mut h, |h| h.hover_at(to));
        assert!(did.tally.resolved <= 20 && did.visited == 0, "{did:?}");
        assert!(did.compared < 400, "{did:?}");
    }
    h.drop_at(mid);
    h.run_steps(3);
    let all = y(&h);
    assert!(all[0] != 0.0 && all.iter().all(|v| *v == all[0]), "{all:?}");
    settle(&mut h);
    click(&mut h, "Prop door");
    for _ in 0..4 {
        nothing(&frame(&mut h, |_| ()));
    }
    assert!(h.query_by_label("Search options").is_some());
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
            asked: Default::default(),
            place: None,
        };
        fn has<T>(list: List<T>, name: &str) -> bool {
            list.iter().any(|(n, _)| n.ends_with(name))
        }
        assert_eq!(choices.blocks("nothing").len(), 0);
        let (entities, blocks) = (choices.entities(), choices.blocks("patrol"));
        (has(entities, name), has(blocks, name))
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
            assert!(made <= 300, "{what}: the marks of {made} items made");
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
const STEPS: [(&str, usize, fn(&mut Harness<'static, App>)); 20] = [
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
        push(h, Cmd::Select(Some(vec![2])))
    }),
    // (With as many items as the one before has, and no edit between.)
    ("another group selected", 700, |h| {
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
/// every frame: still, with one selected and moved, a group of them, another, one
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
    for i in [2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 17, 18, 19] {
        let (may, moved) = (STEPS[i].1, differing(&live[i - 1], &live[i]));
        println!("{}: changes {moved} pixels", STEPS[i].0);
        assert!(moved > may, "{}: {moved} pixels", STEPS[i].0);
    }
}

/// What a decal drag costs the editor in the old street with 100 decals on its
/// ground (issue #373): the frame of each edit, the budgets made in the frame,
/// and the items. `TRINO_DRAG_MARKS=0` times the same drag of an entity with no
/// decal in the scene.
/// `cargo test --release -p trino-editor --bin trino-editor
/// the_old_streets_decal_drag -- --ignored --nocapture --test-threads=1`.
#[test]
#[ignore = "a timing, printed: changes cwd/env"]
fn the_old_streets_decal_drag() {
    let setup = |repo: &std::path::Path, project: &std::path::Path| {
        // (The engine's test content leaves the street out: put it back.)
        for dir in ["assets", "scenes", "prefabs"] {
            crate::ui_tests::copy_tree(&repo.join(dir), &project.join(dir));
        }
        let file = project.join("scenes/old-street.scene.ron");
        let scene = std::fs::read_to_string(&file).unwrap();
        let mut marks = String::new();
        let count = std::env::var("TRINO_DRAG_MARKS").map_or(100, |n| n.parse().unwrap());
        for k in 0..count {
            let (x, z) = (k % 10, k / 10);
            let (x, z) = (x as f32 * 0.5 - 2.25, z as f32 * 2.0 - 4.0);
            marks.push_str(&format!(
                "        (name: \"mark{k}\", static: true, transform: (pos: ({x:?}, 5.0, {z:?}), \
                 rot: (-90.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \
                 \"materials/decal-leak\", size: (0.4, 0.4, 20.0)))),\n"
            ));
        }
        let mut scene =
            scene.replacen("    entities: [\n", &format!("    entities: [\n{marks}"), 1);
        for name in ["ground", "cobbles"] {
            // (An entity a console hides is never `static`: these are drawn
            // everywhere here, so the marks have something to lie on.)
            let start = scene.find(&format!("(name: \"{name}\", ")).unwrap();
            let end = start + scene[start..].find('\n').unwrap();
            let line = scene[start..end].replacen(
                ", platforms: (n64: Some((disabled: true)), n3ds: Some((disabled: true)))",
                "",
                1,
            );
            let line = line.replacen("\", ", "\", static: true, ", 1);
            scene.replace_range(start..end, &line);
        }
        std::fs::write(&file, scene).unwrap();
    };
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = crate::ui_tests::temp_project_app_with(size, setup) else {
        return;
    };
    h.state_mut()
        .cmds
        .push(Cmd::OpenScene("scenes/old-street.scene.ron".into()));
    h.run_steps(30);
    let items = h.state().resolved.items.len();
    let decals = |i: &trino_scene::DrawItem| i.art.as_ref().is_some_and(|a| a.decal.is_some());
    let marks = h
        .state()
        .resolved
        .items
        .iter()
        .filter(|i| decals(i))
        .count();
    let at = h
        .state()
        .doc
        .scene
        .entities
        .iter()
        .position(|e| e.name == "mark0" || e.name == "ground")
        .unwrap();
    let median = |mut t: Vec<std::time::Duration>| {
        t.sort();
        t[t.len() / 2]
    };
    let mut frames = Vec::new();
    for _ in 0..31 {
        let mark = h.state_mut().doc.scene.get_mut(&[at]).unwrap();
        mark.transform.pos[0] += 0.01;
        let start = std::time::Instant::now();
        h.step();
        frames.push(start.elapsed());
    }
    let budgets = (0..5)
        .map(|_| {
            let start = std::time::Instant::now();
            std::hint::black_box(h.state().platform_budgets());
            start.elapsed()
        })
        .collect();
    println!(
        "old street, marks {marks}, {items} items: a dragged frame {:?}, the budgets alone {:?}",
        median(frames),
        median(budgets)
    );
    drop(h);
    leave_temp_project(&repo);
}
