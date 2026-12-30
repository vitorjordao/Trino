//! What a click in the Scene view takes (#414): what is drawn under the pointer,
//! and on a click again what is behind it.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use std::sync::Arc;

use eframe::egui::{self, Pos2};
use egui_kittest::Harness;
use trino_core::{Color, DynVertex, DynamicMesh, Vec3};
use trino_scene::{AnimComponent, Entity, MaterialDef, ModelComponent, Prefab, PrefabInstance};

use crate::app::{App, Cmd, Tab};
use crate::large_scene::{LARGE, at_the_probe, busy, editor as large, settle};
use crate::parts::PARTS;
use crate::ui_tests::leave_temp_project;
use crate::ui_tests_kept::{Window, editor};
use crate::ui_tests_shell::scene_proj;
use crate::ui_tests_tools::{gizmo, hold_up};

fn model(name: &str, path: &str, at: [f32; 3], scale: f32) -> Entity {
    let mut e = Entity::new(name).at(at);
    e.model = Some(ModelComponent::new(path));
    e.transform.scale = [scale; 3];
    e
}

/// Give the model `logical` these triangles, seen from both sides, and the box
/// around them.
pub(crate) fn shape(app: &mut App, logical: &str, triangles: &[[Vec3; 3]]) {
    let back = |[a, b, c]: &[Vec3; 3]| [*a, *c, *b];
    let both = triangles.iter().copied().chain(triangles.iter().map(back));
    let toward = Vec3::new(0.0, 0.0, -1.0);
    let vertices: Vec<DynVertex> = (both.flatten())
        .map(|p| DynVertex::new(p, toward, Color::WHITE))
        .collect();
    let indices: Vec<u16> = (0..vertices.len() as u16).collect();
    let mesh = DynamicMesh::new(&vertices, &indices);
    let mut bytes = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut bytes).unwrap();
    let asset = app.project.models.get_mut(logical).unwrap();
    let each = |i: usize, of: fn(f32, f32) -> f32| {
        let part = |v: &DynVertex| [v.position.x, v.position.y, v.position.z][i];
        vertices.iter().map(part).reduce(of).unwrap()
    };
    asset.min = [0, 1, 2].map(|i| each(i, f32::min));
    asset.max = [0, 1, 2].map(|i| each(i, f32::max));
    asset.tmdl = Arc::new(bytes);
    app.project.generation += 1;
}

/// Two triangles from four corners, in order.
pub(crate) fn quad(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> [[Vec3; 3]; 2] {
    [[a, b, c], [a, c, d]]
}

/// A band along the diagonal of a square four units wide.
fn diagonal() -> [[Vec3; 3]; 2] {
    let v = |x: f32, y: f32| Vec3::new(x, y, 0.0);
    quad(v(-2.0, -1.8), v(-1.8, -2.0), v(2.0, 1.8), v(1.8, 2.0))
}

pub(crate) fn click_at(h: &mut Harness<'static, App>, pos: Pos2) -> Option<String> {
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(3);
    selected(h)
}

fn selected(h: &Harness<'static, App>) -> Option<String> {
    let doc = &h.state().doc;
    let path = doc.sel.active()?;
    doc.scene.get(path).map(|e| e.name.clone())
}

pub(crate) fn on_screen(h: &Harness<'static, App>, at: [f32; 3]) -> Pos2 {
    let at = Vec3::new(at[0], at[1], at[2]);
    scene_proj(h).project(at).expect("in the view")
}

/// A click, with nothing selected before it, where `at` is in the world.
fn fresh_click(h: &mut Harness<'static, App>, at: [f32; 3]) -> Option<String> {
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    let pos = on_screen(h, at);
    click_at(h, pos)
}

/// A thin model across the view in front of a small one, inside its box: the
/// click takes the one drawn there.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_click_takes_what_is_drawn_not_the_nearest_box() {
    let thin = model("thin", "models/crate", [0.0, 0.0, -2.0], 1.0);
    let small = model("small", "models/cube", [0.9, -0.9, 0.0], 0.5);
    let Some((mut h, _tmp, repo)) = editor(vec![thin, small]) else {
        return;
    };
    shape(h.state_mut(), "models/crate", &diagonal());
    h.run_steps(3);
    assert_eq!(
        fresh_click(&mut h, [0.9, -0.9, 0.0]).as_deref(),
        Some("small")
    );
    assert_eq!(
        fresh_click(&mut h, [1.4, 1.4, -2.0]).as_deref(),
        Some("thin")
    );
    // Inside its box, where it is not drawn and nothing else is.
    assert_eq!(fresh_click(&mut h, [-1.2, 1.2, -2.0]), None);
    // The pointer over it says the same before the click.
    let at = on_screen(&h, [0.9, -0.9, 0.0]);
    h.hover_at(at);
    h.run_steps(2);
    assert_eq!(h.state().scene_view.hovered(), Some(&[1][..]));
    // A model with no triangles to ask is taken by its box.
    let asset = (h.state_mut().project.models.get_mut("models/crate")).unwrap();
    asset.tmdl = Arc::default();
    assert_eq!(
        fresh_click(&mut h, [-1.2, 1.2, -2.0]).as_deref(),
        Some("thin")
    );
    drop(h);
    leave_temp_project(&repo);
}

/// Inside a room the click takes what is in it, and the wall where there is
/// only wall.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn inside_a_room_a_click_takes_what_is_in_it() {
    let mut room = model("room", "models/crate", [0.0, 0.0, 0.0], 1.0);
    room.transform.scale = [6.0, 4.0, 12.0];
    let thing = model("thing", "models/cube", [0.0, 0.0, 0.0], 0.6);
    let Some((mut h, _tmp, repo)) = editor(vec![room, thing]) else {
        return;
    };
    let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
    // The far wall, the floor and the two sides: the eye is in it.
    let walls = [
        quad(
            v(-1.0, -1.0, 1.0),
            v(1.0, -1.0, 1.0),
            v(1.0, 1.0, 1.0),
            v(-1.0, 1.0, 1.0),
        ),
        quad(
            v(-1.0, -1.0, -1.0),
            v(1.0, -1.0, -1.0),
            v(1.0, -1.0, 1.0),
            v(-1.0, -1.0, 1.0),
        ),
        quad(
            v(-1.0, -1.0, -1.0),
            v(-1.0, -1.0, 1.0),
            v(-1.0, 1.0, 1.0),
            v(-1.0, 1.0, -1.0),
        ),
        quad(
            v(1.0, -1.0, -1.0),
            v(1.0, -1.0, 1.0),
            v(1.0, 1.0, 1.0),
            v(1.0, 1.0, -1.0),
        ),
    ];
    let def = MaterialDef {
        double_sided: true,
        ..Default::default()
    };
    let app = h.state_mut();
    app.lib.materials.insert("materials/two-sided".into(), def);
    let room = app.doc.scene.get_mut(&[0]).unwrap();
    room.model.as_mut().unwrap().material = Some("materials/two-sided".into());
    shape(app, "models/crate", walls.as_flattened());
    settle(&mut h);
    assert_eq!(
        fresh_click(&mut h, [0.0, 0.0, 0.0]).as_deref(),
        Some("thing")
    );
    assert_eq!(
        fresh_click(&mut h, [2.5, 1.0, 12.0]).as_deref(),
        Some("room")
    );
    drop(h);
    leave_temp_project(&repo);
}

/// A click again at the same place takes what is behind, and after the last the
/// first; anywhere else starts over. A pin wins inside its circle wherever it
/// is.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_click_again_takes_the_next_thing_behind() {
    // In a line from the eye, (0, 1.5, -9).
    let front = model("front", "models/cube", [0.0, 0.0, 0.0], 0.8);
    let back = model("back", "models/cube", [0.0, -0.5, 3.0], 1.2);
    let mark = Entity::new("mark").at([2.0, -0.5, 3.0]);
    let before = model("before the mark", "models/cube", [1.5, 0.0, 0.0], 0.8);
    let Some((mut h, _tmp, repo)) = editor(vec![front, back, mark, before]) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    let pos = on_screen(&h, [0.0, 0.0, 0.0]);
    for name in ["front", "back", "front", "back"] {
        h.run_steps(30);
        assert_eq!(click_at(&mut h, pos).as_deref(), Some(name));
    }
    // Elsewhere, and back: the first again.
    assert_eq!(fresh_click(&mut h, [-3.0, 0.0, 0.0]), None);
    assert_eq!(click_at(&mut h, pos).as_deref(), Some("front"));
    assert_eq!(
        fresh_click(&mut h, [2.0, -0.5, 3.0]).as_deref(),
        Some("mark")
    );
    drop(h);
    leave_temp_project(&repo);
}

/// The editor on a cube, `behind` it, and an instance of a prefab of one cube
/// this wide at the origin, nothing selected: the scene's entities 0 and 1.
fn a_chest_before_a_cube(lid: f32, behind: [f32; 3], wide: f32) -> Option<Window> {
    let behind = model("behind", "models/cube", behind, wide);
    let mut opened = editor(vec![behind])?;
    let h = &mut opened.0;
    let mut root = Entity::new("Chest");
    root.children
        .push(model("lid", "models/cube", [0.0; 3], lid));
    let app = h.state_mut();
    let prefab = Prefab::new(root);
    app.lib.prefabs.insert("prefabs/chest".into(), prefab);
    let mut chest = Entity::new("chest");
    chest.prefab = Some(PrefabInstance::new("prefabs/chest"));
    app.doc.scene.entities.push(chest);
    app.cmds.push(Cmd::Select(None));
    h.run_steps(8);
    Some(opened)
}

/// A click again goes on where an arrow of the gizmo, first the instance's and
/// then the part's, comes up under the pointer.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_click_again_goes_on_under_an_arrow_of_the_gizmo() {
    let Some((mut h, _tmp, repo)) = a_chest_before_a_cube(3.0, [0.0, 0.0, 5.0], 4.0) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::Select(Some(vec![1])));
    h.run_steps(30);
    let (g, proj) = (gizmo(&mut h), scene_proj(&h));
    let up = Vec3::new(0.0, g.len * 0.8, 0.0);
    let arrow = proj.project(g.origin + up).unwrap();
    h.state_mut().cmds.push(Cmd::Select(None));
    for path in [vec![1], vec![1, PARTS, 0], vec![0]] {
        h.run_steps(30);
        click_at(&mut h, arrow);
        assert_eq!(h.state().doc.sel.active(), Some(&path));
    }
    drop(h);
    leave_temp_project(&repo);
}

/// An instance is taken whole, then by the part under the pointer, then what is
/// behind it, and round again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_click_again_goes_into_an_instance_and_behind_it() {
    // In a line from the eye, (0, 1.5, -9).
    let Some((mut h, _tmp, repo)) = a_chest_before_a_cube(0.8, [0.0, -0.5, 3.0], 1.2) else {
        return;
    };
    let pos = on_screen(&h, [0.0; 3]);
    let part = vec![1, PARTS, 0];
    for path in [vec![1], part.clone(), vec![0], vec![1], part.clone()] {
        h.run_steps(30);
        click_at(&mut h, pos);
        assert_eq!(h.state().doc.sel.active(), Some(&path));
    }
    // A click on an arrow of the part's gizmo is the gizmo's.
    h.state_mut().cmds.push(Cmd::Select(Some(vec![1])));
    h.run_steps(30);
    let (g, proj) = (gizmo(&mut h), scene_proj(&h));
    let up = Vec3::new(0.0, g.len * 0.8, 0.0);
    let arrow = proj.project(g.origin + up).unwrap();
    h.state_mut().cmds.push(Cmd::Select(Some(part.clone())));
    h.run_steps(30);
    click_at(&mut h, arrow);
    assert_eq!(h.state().doc.sel.active(), Some(&part));
    // An edit undone between two clicks: the second still goes on.
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(30);
    click_at(&mut h, pos);
    let (from, way) = hold_up(&mut h, egui::Modifiers::NONE);
    h.drop_at(from + way * 55.0);
    h.run_steps(30);
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(30);
    assert_eq!(h.state().doc.sel.active(), Some(&vec![1]));
    click_at(&mut h, pos);
    assert_eq!(h.state().doc.sel.active(), Some(&part));
    drop(h);
    leave_temp_project(&repo);
}

/// The triangles under a pointer at rest are gone through once, and those of
/// the game running not at all.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_pointer_at_rest_asks_no_triangles_again() {
    let cube = model("cube", "models/cube", [0.0; 3], 2.0);
    let Some((mut h, _tmp, repo)) = editor(vec![cube]) else {
        return;
    };
    let pos = on_screen(&h, [0.0; 3]);
    crate::dress::WALKED.set(0);
    h.hover_at(pos);
    h.run_steps(3);
    assert_eq!(h.state().scene_view.hovered(), Some(&[0][..]));
    assert_eq!(crate::dress::WALKED.get(), 1);
    h.run_steps(30);
    assert_eq!(crate::dress::WALKED.get(), 1, "the pointer is at rest");
    assert_eq!(h.state().scene_view.hovered(), Some(&[0][..]));
    // The camera moves: nothing is asked until it is still.
    h.state_mut()
        .scene_view
        .cam
        .focus(Vec3::new(0.2, 0.0, 0.0), 2.0);
    h.run_steps(2);
    assert_eq!(crate::dress::WALKED.get(), 1, "the view is moving");
    // The same of the Game view, and of the game run in it.
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(8);
    let mut over = (1..40).flat_map(|x| (1..25).map(move |y| (x, y)));
    let found = over.find_map(|(x, y)| {
        let at = Pos2::new(x as f32 * 40.0, y as f32 * 40.0);
        h.hover_at(at);
        h.run_steps(2);
        h.state().game_view.hovered().map(|_| at)
    });
    let at = found.expect("the cube in the Game view");
    crate::dress::WALKED.set(0);
    h.run_steps(30);
    assert_eq!(crate::dress::WALKED.get(), 0, "the pointer is at rest");
    h.state_mut().cmds.push(Cmd::PlayHere);
    h.run_steps(8);
    assert!(h.state().game_view.play.is_some());
    crate::dress::WALKED.set(0);
    for step in 0..30 {
        h.hover_at(at + egui::vec2((step % 3) as f32, 0.0));
        h.run_steps(1);
    }
    assert_eq!(crate::dress::WALKED.get(), 0, "the game is running");
    h.state_mut().cmds.push(Cmd::StopPlayHere);
    h.run_steps(3);
    drop(h);
    leave_temp_project(&repo);
}

/// A limb that walks out from under a pointer at rest is not under it any more.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_pointer_at_rest_loses_what_walks_away_from_it() {
    let mut walker = model("walker", "models/robot", [0.0, -1.0, 0.0], 2.0);
    walker.model.as_mut().unwrap().anim = Some(AnimComponent {
        clip: "walk".into(),
        speed: 1.0,
    });
    let Some((mut h, _tmp, repo)) = editor(vec![walker]) else {
        return;
    };
    // (The clip is put at chosen times: no clock of the machine's.)
    let pose = |h: &mut Harness<'static, App>, time: f32| {
        h.state_mut().clip_time = Some(time);
        h.run_steps(2);
    };
    let proj = scene_proj(&h);
    let (wide, tall) = (90, 120);
    let grid: Vec<Pos2> = (0..tall)
        .flat_map(|y| (0..wide).map(move |x| (x - wide / 2, y - tall / 2)))
        .map(|(x, y)| proj.rect.center() + egui::vec2(x as f32, y as f32) * 4.0)
        .collect();
    let surfaces = |h: &Harness<'static, App>| -> Vec<bool> {
        let app = h.state();
        let (input, view) = (app.view_input(), &app.scene_view);
        let hit = |at: &Pos2| view.surface_at(&proj, &input, *at, false).is_some();
        grid.iter().map(hit).collect()
    };
    pose(&mut h, 0.0);
    let first = surfaces(&h);
    // Where it is at first and not at a later time, well inside and well
    // outside: the points beside say the same.
    let wide = wide as usize;
    let beside = |i: usize| [i - wide, i - 1, i, i + 1, i + wide];
    let left = (1..40).find_map(|step| {
        let time = step as f32 * 0.05;
        pose(&mut h, time);
        let now = surfaces(&h);
        let inner = wide + 1..grid.len() - wide - 1;
        let mut inner = inner.filter(|i| (1..wide - 1).contains(&(i % wide)));
        let gone = |i: &usize| beside(*i).iter().all(|n| first[*n] && !now[*n]);
        inner.find(gone).map(|i| (grid[i], time))
    });
    let (at, later) = left.expect("a limb that moves");
    pose(&mut h, 0.0);
    h.hover_at(at);
    h.run_steps(3);
    let over = h.state().scene_view.hovered().map(<[usize]>::to_vec);
    assert_eq!(over, Some(vec![0]), "over the limb");
    pose(&mut h, later);
    assert_eq!(h.state().scene_view.hovered(), None, "the limb is gone");
    pose(&mut h, 0.0);
    assert_eq!(h.state().scene_view.hovered(), Some(&[0][..]), "and back");
    drop(h);
    leave_temp_project(&repo);
}

/// Where on screen the middle of the model nearest the middle of the view is.
fn a_model_near_the_middle(h: &Harness<'static, App>) -> Pos2 {
    let app = h.state();
    let proj = scene_proj(h);
    let shown = app.resolved.items.iter().filter_map(|item| {
        let asset = app.project.model_by_id(item.model.as_ref()?.0)?;
        let [a, b] = [asset.min, asset.max].map(|[x, y, z]| Vec3::new(x, y, z));
        proj.project(item.matrix.transform_point((a + b) * 0.5))
    });
    let far = |p: &Pos2| p.distance(proj.rect.center());
    let near = shown.min_by(|a, b| far(a).total_cmp(&far(b)));
    near.expect("a model in the level")
}

/// A click in a scene of ten thousand entities goes through the triangles of the
/// few the pointer is over, and takes less than a frame.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_click_in_a_large_scene_asks_the_few_under_it() {
    let Some((mut h, _tmp, repo)) = large(10_000, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(2);
    at_the_probe(&mut h);
    h.state_mut().cmds.push(Cmd::Select(None));
    settle(&mut h);
    let mid = a_model_near_the_middle(&h);
    h.hover_at(mid);
    h.run_steps(2);
    crate::dress::WALKED.set(0);
    let from = busy();
    let taken = click_at(&mut h, mid);
    println!("a click and its frames: {:?} of the thread", busy() - from);
    assert!(taken.is_some(), "that part, or what is before it");
    let walked = crate::dress::WALKED.get();
    assert!((1..=24).contains(&walked), "{walked} meshes");
    drop(h);
    leave_temp_project(&repo);
}
