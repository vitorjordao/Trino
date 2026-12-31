//! The editor on a large level (issue #329): a generated scene, the time and
//! the work of what a person does with it, with no window.
//!
//! ```text
//! TRINO_LARGE=500,2000,10000 cargo test --release -p trino-editor large_scene_table -- \
//!     --ignored --nocapture --test-threads=1
//! ```

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_scene::{
    ColliderComponent, Entity, ModelComponent, PropField, PropValue, PropsComponent, Scene,
    ShapeDef,
};

use crate::app::{App, Cmd};
use crate::tools::Look;
use crate::ui_tests::{leave_temp_project, temp_project_app_timed};

/// Counts what the tests allocate, by thread: the bytes it asked for (a copy
/// of the scene is a lot of them, however fast the machine), and those it
/// holds.
pub struct Counting;

thread_local! {
    static ASKED: Cell<u64> = const { Cell::new(0) };
    static HELD: Cell<isize> = const { Cell::new(0) };
}

fn note(size: usize) {
    let _ = ASKED.try_with(|a| a.set(a.get() + size as u64));
    let _ = HELD.try_with(|h| h.set(h.get() + size as isize));
}

fn freed(size: usize) {
    let _ = HELD.try_with(|h| h.set(h.get() - size as isize));
}

// SAFETY: every call goes to `System` unchanged; the counters allocate nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        freed(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        freed(l.size());
        note(new);
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

/// The bytes this thread has asked for so far.
pub fn asked() -> u64 {
    ASKED.with(Cell::get)
}

/// The bytes this thread asked for and did not give back.
pub fn held() -> isize {
    HELD.with(Cell::get)
}

/// The time this thread has had a processor for, which what else the machine
/// runs changes little; the clock on the wall elsewhere than on Linux and macOS.
pub fn busy() -> std::time::Duration {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        unsafe extern "C" {
            fn clock_gettime(clock: i32, to: *mut [i64; 2]) -> i32;
        }
        const THREAD_CPUTIME: i32 = if cfg!(target_os = "macos") { 16 } else { 3 };
        let mut t = [0i64; 2];
        // SAFETY: `t` is a `timespec` of a 64-bit Linux or macOS, written whole.
        if unsafe { clock_gettime(THREAD_CPUTIME, &mut t) } == 0 {
            return std::time::Duration::new(t[0] as u64, t[1] as u32);
        }
    }
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed()
}

/// The entity the measures select, move and edit: near the end of the scene,
/// so nothing gets it for free by stopping at the first difference.
pub const PROBE: &str = "probe";

const MODELS: [&str; 4] = [
    "models/crate",
    "models/rock",
    "models/pillar",
    "models/wall",
];

/// A level of `n` entities in groups of fifty: a model on one in five, a
/// collider on three in ten, data on one in two.
pub fn level(n: usize) -> Scene {
    let side = (n as f32).sqrt().ceil() as usize;
    let mut scene = Scene::new("large");
    let mut group = Entity::new("group-000");
    for i in 0..n {
        if i % 50 == 0 {
            if i > 0 {
                let next = Entity::new(format!("group-{:03}", i / 50));
                scene.entities.push(std::mem::replace(&mut group, next));
            }
            continue; // the group is an entity itself
        }
        let (x, z) = ((i % side) as f32, (i / side) as f32);
        let mut e = Entity::new(format!("part-{i:05}")).at([x * 3.0, 0.0, z * 3.0]);
        e.transform.rot[1] = (i % 8) as f32 * 45.0;
        // (Shifted past the groups' own places, for the counts to be exact.)
        let k = i - i / 50 - 1;
        let of = |share: usize, per: usize| (k * share / per) != ((k + 1) * share / per);
        if of(n / 5, n - n / 50) {
            e.model = Some(ModelComponent::new(MODELS[i % MODELS.len()]));
        }
        if of(n * 3 / 10, n - n / 50) {
            e.collider = Some(ColliderComponent {
                shape: ShapeDef::Box {
                    size: [1.0, 2.0, 1.0],
                },
                ..Default::default()
            });
        }
        if of(n / 2, n - n / 50) {
            let field = |key: &str, value| PropField {
                key: key.into(),
                value,
            };
            e.props = Some(PropsComponent {
                kind: "patrol".into(),
                enabled: true,
                fields: vec![
                    field("speed", PropValue::F32(1.5)),
                    field("sight", PropValue::F32(4.0)),
                    field("door", PropValue::Entity("group-000/part-00001".into())),
                ],
            });
        }
        if i == n - 2 {
            e.name = PROBE.into();
        }
        group.children.push(e);
    }
    scene.entities.push(group);
    scene
}

/// (The first scene has a `warp`: a kind the schema lacks fails the bake.)
const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "patrol", fields: [
        (key: "speed", default: F32(1.1), min: 0.0, max: 6.0),
        (key: "sight", default: F32(4.0), min: 0.5, max: 8.0),
        (key: "door", default: Entity("")),
    ]),
    (kind: "guard", fields: [
        (key: "post", default: Block((entity: "")), block: "patrol"),
    ]),
    (kind: "warp", fields: [
        (key: "to", default: Entity("")),
        (key: "lift", default: F32(0.25)),
        (key: "keep_speed", default: Bool(false)),
    ]),
])"#;

/// `level(n)` in `files` files of as many groups: its own, and its parts'.
fn write_level(n: usize, files: usize, scenes: &std::path::Path) {
    let mut own = level(n);
    let groups = own.entities.len().div_ceil(files);
    std::fs::create_dir_all(scenes.join("large")).unwrap();
    for i in (1..files).rev() {
        let mut part = Scene::new(i.to_string());
        part.entities = own.entities.split_off(i * groups);
        own.parts.insert(0, format!("large/{i}"));
        let file = scenes.join(format!("large/{i}.scene.ron"));
        std::fs::write(file, part.to_ron()).unwrap();
    }
    std::fs::write(scenes.join("large.scene.ron"), own.to_ron()).unwrap();
}

/// The editor open on a project whose `scenes/large.scene.ron` is `level(n)`,
/// in as many files, still showing its first scene.
pub fn editor(
    n: usize,
    files: usize,
) -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    let opened = temp_project_app_timed(egui::vec2(1600.0, 1000.0), 1.0 / 60.0, |_, to| {
        std::fs::write(to.join("assets/props.schema.ron"), SCHEMA).unwrap();
        write_level(n, files, &to.join("scenes"));
    })?;
    let project = &opened.0.state().project;
    assert!(MODELS.iter().all(|m| project.models.contains_key(*m)));
    // Unsaved edits are kept on the side, as in a person's session.
    let mut opened = opened;
    let every = crate::autosave::EVERY;
    let keep = crate::autosave::Autosave::start(opened.1.path(), every).unwrap();
    opened.0.state_mut().autosave = Some(keep);
    Some(opened)
}

pub const LARGE: &str = "scenes/large.scene.ron";

/// The probe's path.
pub fn probe(scene: &Scene) -> Vec<usize> {
    crate::ui_tests::find(scene, PROBE)
}

/// Select the probe and look at it from near, with a block that refers to
/// another one: where on screen its middle is, which the Move tool drags
/// anywhere.
pub fn at_the_probe(h: &mut Harness<'static, App>) -> egui::Pos2 {
    let path = probe(&h.state().doc.scene);
    let app = h.state_mut();
    app.cmds.push(Cmd::Select(Some(path.clone())));
    let e = app.doc.scene.get_mut(&path).unwrap();
    if !e.blocks().any(|b| b.kind == "guard") {
        let mut blocks: Vec<_> = e.blocks().cloned().collect();
        let post = PropValue::Block(Default::default());
        blocks.push(PropsComponent::new("guard").with("post", post));
        e.set_blocks(blocks);
    }
    let at = crate::ops::world_position(&app.doc.scene, &path).unwrap();
    let eye = at + trino_core::Vec3::new(3.0, 9.0, -14.0);
    app.scene_view.cam.look_from(eye, at);
    settle(h);
    let proj = crate::ui_tests_shell::scene_proj(h);
    proj.project(at).expect("the probe in the view")
}

/// Put all there is under one entity, and select it.
pub fn under_one_root(h: &mut Harness<'static, App>) {
    let scene = &mut h.state_mut().doc.scene;
    let mut root = Entity::new("root");
    root.children = std::mem::take(&mut scene.entities);
    scene.entities.push(root);
    h.state_mut().cmds.push(Cmd::Select(Some(vec![0])));
    settle(h);
}

/// Go on dragging something from the Assets panel into the view.
pub fn carry(h: &mut Harness<'static, App>, material: &str, to: egui::Pos2) {
    let payload = crate::viewport::AssetPayload::Material(material.into());
    egui::DragAndDrop::set_payload(&h.ctx, payload);
    h.hover_at(to);
}

#[test]
fn the_generated_level_has_what_it_says() {
    for n in [500, 2_000, 10_000] {
        let s = level(n);
        let (mut all, mut models, mut colliders, mut props) = (0, 0, 0, 0);
        s.walk(|_, e| {
            all += 1;
            models += usize::from(e.model.is_some());
            colliders += usize::from(e.collider.is_some());
            props += usize::from(e.props.is_some());
        });
        assert_eq!(
            (all, models, colliders, props),
            (n, n / 5, n * 3 / 10, n / 2)
        );
        assert_eq!(Scene::from_ron(&s.to_ron()).unwrap(), s);
    }
}

/// Run it until the view is still: the camera arrives, the flash of a
/// selection ends, and what a thread makes meanwhile comes.
pub fn settle(h: &mut Harness<'static, App>) {
    let since = Instant::now();
    let mut still = 0;
    while still < 5 || since.elapsed().as_secs_f32() < 0.9 {
        let eye = h.state().scene_view.cam.eye();
        h.step();
        still = match h.state().scene_view.cam.eye() == eye {
            true => still + 1,
            false => 0,
        };
    }
    made(h);
}

/// Run it until the threads have made what they make of the scene as it is.
/// One starts with a copy of the scene, in the frame it starts in, once the
/// one before it is done: on a slow machine that is long after the scene is
/// still.
pub fn made(h: &mut Harness<'static, App>) {
    let since = Instant::now();
    let mut still = 0;
    // (What follows one that is done starts a frame later.)
    while still < 3 {
        assert!(since.elapsed().as_secs() < 120, "a thread never ends");
        let asked = h.state().groups.asked();
        h.step();
        // (The Inspector asks for a scene's problems while nothing is
        // selected: with a selection nobody takes them, and none starts.)
        let unasked = h.state().groups.asked() == asked;
        still = match h.state().all_made(unasked) {
            true => still + 1,
            false => 0,
        };
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Milliseconds by the clock on the wall and of this thread's work, and
/// megabytes asked for.
type Cost = [f64; 3];

fn cost(f: impl FnOnce()) -> Cost {
    let (wall, cpu, a) = (Instant::now(), busy(), asked());
    f();
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
    let mb = (asked() - a) as f64 / 1e6;
    [ms(wall.elapsed()), ms(busy() - cpu), mb]
}

/// The median of each of the three.
fn median(costs: Vec<Cost>) -> Cost {
    std::array::from_fn(|k| {
        let mut all: Vec<f64> = costs.iter().map(|c| c[k]).collect();
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    })
}

/// `runs` frames, `edit` before each: the frame, and the triangles egui makes
/// of what it drew (the window's work, which a harness leaves out).
fn frames(
    h: &mut Harness<'static, App>,
    runs: usize,
    mut edit: impl FnMut(&mut App, usize),
) -> (Cost, Cost) {
    frames_of(h, runs, |h, i| edit(h.state_mut(), i))
}

/// [`frames`], what comes before each done to the window (one event at most:
/// each has a frame).
fn frames_of(
    h: &mut Harness<'static, App>,
    runs: usize,
    mut before: impl FnMut(&mut Harness<'static, App>, usize),
) -> (Cost, Cost) {
    let (mut frame, mut triangles) = (Vec::new(), Vec::new());
    for i in 0..runs {
        before(h, i);
        frame.push(cost(|| h.step()));
        let shapes = h.output().shapes.clone();
        triangles.push(cost(|| drop(h.ctx.tessellate(shapes, 1.0))));
    }
    (median(frame), median(triangles))
}

/// The bytes the undo steps of two hundred moves of one entity hold.
fn undo_memory(n: usize) -> isize {
    let mut doc = crate::doc::Doc::scene("x".into(), level(n), String::new());
    let path = probe(&doc.scene);
    let before = held();
    for i in 0..200 {
        doc.scene.get_mut(&path).unwrap().transform.pos[0] = i as f32 + 0.5;
        assert!(doc.commit(true));
    }
    held() - before
}

/// What an undo step holds is the edit, whatever the scene has.
#[test]
fn two_hundred_undo_steps_hold_two_hundred_moves() {
    let (small, large) = (undo_memory(500), undo_memory(10_000));
    assert!(large < 100_000, "{large} bytes");
    assert!((large - small).abs() < 10_000, "{small} and {large} bytes");
}

/// The numbers of ADR 0109 for a selection of 1, 20, 100 and every part, for
/// the sizes in `TRINO_LARGE`; without it, nothing. Each value is dragged by
/// the pointer in the Inspector, and the list of a reference is opened.
#[test]
#[ignore = "a measure: run alone, in release, with TRINO_LARGE and --nocapture"]
fn selection_table() {
    let sizes = std::env::var("TRINO_LARGE").unwrap_or_default();
    println!();
    for n in sizes.split(',').filter_map(|n| n.parse::<usize>().ok()) {
        let Some((mut h, _tmp, repo)) = editor(n, 1) else {
            return;
        };
        h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
        h.run_steps(6);
        // (The probe has data: it is the one shown, and the rest follow it.)
        let mut parts = vec![probe(&h.state().doc.scene)];
        let scene = &h.state().doc.scene;
        scene.walk(|p, e| parts.extend(e.children.is_empty().then(|| p.to_vec())));
        for many in [1, 20, 100, parts.len()] {
            let row = |what: &str, ([wall, cpu, mb], [_, triangles, _]): (Cost, Cost)| {
                println!(
                    "| {n} | {many} | {what} | {wall:.2} ms | {cpu:.2} ms | {triangles:.2} ms | {mb:.3} MB |"
                );
            };
            h.state_mut().doc.select_many(parts[..many].to_vec());
            settle(&mut h);
            row("idle", frames(&mut h, 15, |_, _| ()));
            for field in ["Position Y", "Prop speed"] {
                h.get_by_label(field).scroll_to_me();
                settle(&mut h);
                let mid = h.get_by_label(field).rect().center();
                h.hover_at(mid);
                h.run_steps(2);
                h.drag_at(mid);
                h.step();
                let along = |h: &mut Harness<'static, App>, i: usize| {
                    h.hover_at(mid + egui::vec2(4.0 + (i % 12) as f32 * 3.0, 0.0));
                };
                let edits = h.state().doc.edits;
                let first = frames_of(&mut h, 1, along);
                row(&format!("{field} dragged: it starts"), first);
                row(
                    &format!("{field} dragged"),
                    frames_of(&mut h, 11, |h, i| along(h, i + 1)),
                );
                h.drop_at(mid);
                h.run_steps(3);
                assert!(h.state().doc.edits > edits, "{field} of {many}");
            }
            // (The drag made the scene another: its names are gone through.)
            let list = h.get_by_label("Prop door");
            list.scroll_to_me();
            list.click_accesskit();
            let mut most = [[0.0; 3]; 2];
            for _ in 0..5 {
                let (frame, triangles) = frames(&mut h, 1, |_, _| ());
                if frame[1] + triangles[1] > most[0][1] + most[1][1] {
                    most = [frame, triangles];
                }
            }
            row("a reference opens: its longest frame", most.into());
            assert!(h.query_by_label("Search options").is_some());
            row("a reference open", frames(&mut h, 11, |_, _| ()));
            egui::Popup::close_all(&h.ctx);
            h.run_steps(3);
            let undo = |a: &mut App, _: usize| a.cmds.push(Cmd::Undo);
            row("undo", frames(&mut h, 2, undo));
        }
        drop(h);
        leave_temp_project(&repo);
    }
}

/// The numbers of `docs/adr/0099-large-scenes-in-the-editor.md`, for the sizes
/// in `TRINO_LARGE` (`500,2000,10000`); without it, nothing. The level is in
/// `TRINO_LARGE_FILES` files, or in one.
#[test]
#[ignore = "a measure: run alone, in release, with TRINO_LARGE and --nocapture"]
fn large_scene_table() {
    let sizes = std::env::var("TRINO_LARGE").unwrap_or_default();
    let files = std::env::var("TRINO_LARGE_FILES").map_or(1, |n| n.parse().unwrap());
    println!();
    for n in sizes.split(',').filter_map(|n| n.parse::<usize>().ok()) {
        let row = |what: &str, [wall, cpu, mb]: Cost| {
            println!("| {n} | {what} | {wall:.2} ms | {cpu:.2} ms | {mb:.3} MB |");
        };
        let both = |what: &str, (frame, triangles): (Cost, Cost)| {
            row(what, frame);
            row(&format!("{what}: triangles"), triangles);
        };
        let Some((mut h, _tmp, repo)) = editor(n, files) else {
            return;
        };
        // The file read and parsed, and the frame that shows it.
        h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
        row("open", cost(|| h.step()));
        row("first frame", cost(|| h.step()));
        assert_eq!(h.state().doc.scene.name, "large");
        h.run_steps(6);
        settle(&mut h);
        both("idle, nothing selected", frames(&mut h, 31, |_, _| ()));
        let path = probe(&h.state().doc.scene);
        h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
        settle(&mut h);
        both("idle, one selected", frames(&mut h, 31, |_, _| ()));
        h.hover_at(egui::pos2(700.0, 400.0)); // in the Scene view
        h.run_steps(3);
        both("the pointer over the view", frames(&mut h, 31, |_, _| ()));
        crate::ui_tests::click(&mut h, "Prop door");
        both(
            "the list of a reference open",
            frames(&mut h, 15, |_, _| ()),
        );
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
        settle(&mut h);

        // A drag: the button is down, the entity moves on every frame.
        let shift = |a: &mut App, i: usize| {
            let mut e = a.doc.scene.own(&path).unwrap();
            e.transform.pos[1] = 1.0 + i as f32 * 0.25;
        };
        let empty = egui::pos2(700.0, 8.0); // the menu bar's empty end
        h.drag_at(empty);
        h.step();
        both("drag", frames(&mut h, 31, shift));
        h.drop_at(empty);
        h.run_steps(3);
        assert!(h.state().doc.can_undo());
        // One value typed in the Inspector: an undo step each.
        let edit = |a: &mut App, i: usize| shift(a, 100 + i);
        both("edit a field", frames(&mut h, 15, edit));
        // (What reaches further: the whole scene is resolved again.)
        let hide = |a: &mut App, i: usize| {
            a.doc.scene.get_mut(&path).unwrap().visible = i % 2 == 1;
        };
        both("hide one, or show it", frames(&mut h, 16, hide));
        let undo = |a: &mut App, _: usize| a.cmds.push(Cmd::Undo);
        both("undo", frames(&mut h, 9, undo));
        h.state_mut().cmds.push(Cmd::Select(None));
        settle(&mut h);
        let light = |a: &mut App, i: usize| {
            a.doc.scene.environment_mut().light.ambient = 0.2 + i as f32 * 0.01;
        };
        h.drag_at(empty);
        h.step();
        both("drag a value of the scene's", frames(&mut h, 15, light));
        h.drop_at(empty);
        settle(&mut h);
        let orbit = |a: &mut App, _: usize| a.scene_view.cam.orbit(egui::vec2(3.0, 0.0));
        both("the camera turns", frames(&mut h, 15, orbit));
        let mut copy = None;
        let scene: &Scene = &h.state().doc.scene;
        row("a copy of the scene", cost(|| copy = Some(scene.clone())));
        drop(copy);
        let held = undo_memory(n) as f64 / 1e6;
        println!("| {n} | 200 undo steps hold | | | {held:.3} MB |");

        shift(h.state_mut(), 200);
        row(
            "save",
            cost(|| h.state_mut().save_doc(crate::doc::Saving::Asked).unwrap()),
        );

        // A rename and a move, the references following (issue #357): the edit
        // and the frame that shows it, and what reading the references adds.
        // `part-00001` is the door of half the scene, `part-00002` nobody's.
        for (what, one, names) in [
            ("referred to", vec![0, 0], ["hatch", "part-00001"]),
            ("not referred to", vec![0, 1], ["spare", "part-00002"]),
        ] {
            let each = |i: usize| {
                cost(|| {
                    h.state_mut().rename(&one, names[i % 2]);
                    h.step();
                })
            };
            row(
                &format!("rename one {what}"),
                median((0..8).map(each).collect()),
            );
            let each = |i: usize| {
                let (from, to) = [(0, 1), (1, 0)][i % 2];
                let at = [one[1], 0][i % 2];
                h.state_mut().cmds.push(Cmd::Move {
                    paths: vec![vec![from, at]],
                    to: Some(vec![to]),
                    at: [0, one[1]][i % 2],
                });
                cost(|| h.step())
            };
            row(
                &format!("move one {what}"),
                median((0..8).map(each).collect()),
            );
            let app = h.state();
            assert_eq!(app.doc.scene.get(&one).unwrap().name, names[1]);
            let paths = [one.clone()];
            let edit = trino_scene::follow::Reshape::Move {
                paths: &paths,
                parent: Some(&[1]),
                at: 0,
            };
            let each = |_| {
                cost(|| {
                    let refs = app.doc.refs();
                    trino_scene::follow::plan(&app.doc.scene, edit, refs, &app.lib).unwrap();
                })
            };
            row(
                &format!("plan a move {what}"),
                median((0..8).map(each).collect()),
            );
            h.run_steps(3);
        }

        h.state_mut().cmds.push(Cmd::SelectAll);
        settle(&mut h);
        both("idle, all selected", frames(&mut h, 9, |_, _| ()));
        let mut each = Vec::new();
        let scene = &h.state().doc.scene;
        scene.walk(|p, e| each.extend(e.children.is_empty().then(|| p.to_vec())));
        h.state_mut().doc.select_many(each.clone());
        settle(&mut h);
        both("idle, each one selected", frames(&mut h, 9, |_, _| ()));
        let shift = |a: &mut App, i: usize| {
            for path in &each {
                a.doc.scene.own(path).unwrap().transform.pos[1] = 1.0 + i as f32 * 0.25;
            }
        };
        h.drag_at(empty);
        h.step();
        both("drag each one", frames(&mut h, 9, shift));
        h.drop_at(empty);
        h.run_steps(3);
        h.state_mut().cmds.push(Cmd::Select(None));
        let game = crate::app::Tab::Game;
        h.state_mut().cmds.push(Cmd::FocusTab(game));
        h.run_steps(12);
        both("idle, the Game view", frames(&mut h, 9, |_, _| ()));

        // The Scene view's tools, on the one entity.
        // (Shown: the undos above may have left it hidden.)
        h.state_mut().doc.scene.get_mut(&path).unwrap().visible = true;
        h.state_mut()
            .cmds
            .push(Cmd::FocusTab(crate::app::Tab::Scene));
        h.run_steps(12);
        let along = |mid: egui::Pos2, i: usize| mid + egui::vec2(7.0, 4.0) * (i % 24) as f32;
        for (what, vertex, surface) in [
            ("the Move tool", false, false),
            ("the Move tool over surfaces", false, true),
            ("the Move tool by a vertex", true, false),
        ] {
            let tools = &mut h.state_mut().scene_view.tools;
            (tools.vertex, tools.surface) = (vertex, surface);
            let mid = at_the_probe(&mut h);
            h.hover_at(mid);
            h.run_steps(3);
            h.drag_at(mid);
            h.step();
            // (The first of them goes through what the drag can land on.)
            let first = frames_of(&mut h, 1, |h, _| h.hover_at(along(mid, 2)));
            row(&format!("{what}: it starts"), first.0);
            both(
                what,
                frames_of(&mut h, 24, |h, i| h.hover_at(along(mid, i))),
            );
            assert!(h.state().scene_view.tools.dragging());
            h.drop_at(mid);
            h.run_steps(3);
        }
        let tools = &mut h.state_mut().scene_view.tools;
        (tools.vertex, tools.pivot) = (false, crate::tools::Pivot::Center);
        let mid = at_the_probe(&mut h);
        both(
            "edit a field, the pivot at the center",
            frames(&mut h, 15, edit),
        );
        for look in [Look::Wireframe, Look::Colliders] {
            h.state_mut().scene_view.tools.look = look;
            settle(&mut h);
            let what = look.label().to_lowercase();
            let over = |h: &mut Harness<'static, App>, i| h.hover_at(along(mid, i));
            both(
                &format!("{what}, the pointer over it"),
                frames_of(&mut h, 24, over),
            );
            both(&format!("{what}, edit a field"), frames(&mut h, 15, edit));
            both(
                &format!("{what}, the camera turns"),
                frames(&mut h, 15, orbit),
            );
        }
        h.state_mut().scene_view.tools.look = Look::Shaded;
        settle(&mut h);
        let over = |h: &mut Harness<'static, App>, i| carry(h, "materials/none", along(mid, i));
        both(
            "a material carried over the view",
            frames_of(&mut h, 24, over),
        );
        egui::DragAndDrop::clear_payload(&h.ctx);
        crate::ui_tests::click(&mut h, "Prop post");
        both("the list of the blocks open", frames(&mut h, 15, |_, _| ()));
        h.key_press(egui::Key::Escape);
        h.run_steps(3);

        // The level under one entity, as a level often is.
        under_one_root(&mut h);
        both(
            "idle, the root of all selected",
            frames(&mut h, 31, |_, _| ()),
        );
        h.drag_at(empty);
        h.step();
        let shift = |a: &mut App, i: usize| {
            let mut root = a.doc.scene.own(&[0]).unwrap();
            root.transform.pos[1] = 1.0 + i as f32 * 0.25;
        };
        both("drag the root of all", frames(&mut h, 15, shift));
        h.drop_at(empty);
        settle(&mut h);
        drop(h);
        leave_temp_project(&repo);
    }
}
