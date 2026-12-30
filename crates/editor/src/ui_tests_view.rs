//! The switches of the Scene view (#415): the level's lights, and the pins of
//! entities that draw nothing.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui::{self, Pos2};
use egui_kittest::{Harness, kittest::Queryable as _};
use trino_core::Vec3;
use trino_scene::{Entity, ModelComponent, Scene};

use crate::app::{App, Cmd};
use crate::large_scene::{LARGE, editor as large, settle};
use crate::ui_tests::{leave_temp_project, temp_project_app_timed};
use crate::ui_tests_kept::{Window, editor};
use crate::ui_tests_picking::{click_at, on_screen};
use crate::ui_tests_play::Person;
use crate::ui_tests_shell::scene_proj;

const FILE: &str = "scenes/kept.scene.ron";

fn cube(name: &str, at: [f32; 3]) -> Entity {
    let mut e = Entity::new(name).at(at);
    e.model = Some(ModelComponent::new("models/cube"));
    e
}

/// The color of the Scene view's picture where `at` is in the world.
fn color(h: &Harness<'static, App>, at: [f32; 3]) -> [u8; 3] {
    let view = &h.state().scene_view;
    let rect = scene_proj(h).rect;
    let pos = on_screen(h, at) - rect.min;
    let (w, _) = view.internal_size();
    let i = (pos.y as usize * w as usize + pos.x as usize) * 4;
    let px = view.pixels();
    [px[i], px[i + 1], px[i + 2]]
}

/// What the window shows around `pos`.
fn around(h: &mut Harness<'static, App>, pos: Pos2) -> Vec<u8> {
    let image = h.render().expect("a rendered frame");
    let (x, y) = (pos.x as u32, pos.y as u32);
    let square = (y - 8..y + 8).flat_map(|y| (x - 8..x + 8).map(move |x| (x, y)));
    square.flat_map(|(x, y)| image.get_pixel(x, y).0).collect()
}

fn press(h: &mut Harness<'static, App>, key: egui::Key) {
    let over = scene_proj(h).rect.left_bottom() + egui::vec2(40.0, -40.0);
    h.hover_at(over);
    h.run_steps(2);
    h.key_press(key);
    h.run_steps(3);
}

fn untouched(h: &Harness<'static, App>, was: &[u8]) {
    untouched_file(h, FILE, was);
}

fn untouched_file(h: &Harness<'static, App>, file: &str, was: &[u8]) {
    assert!(!h.state().doc.dirty(), "a view's switch is not an edit");
    assert_eq!(std::fs::read(file).unwrap(), was, "nor is the file written");
}

/// A level lit by nothing is black; with its lights off the view lights it, and
/// says so to a screen reader; the key turns them on again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_level_lights_switch_draws_it_under_a_plain_light() {
    let Some((mut h, _tmp, repo)) = editor(vec![cube("cube", [0.0; 3])]) else {
        return;
    };
    let env = h.state_mut().doc.scene.environment_mut();
    env.light.color = [0, 0, 0];
    env.light.ambient = 0.0;
    h.state_mut().cmds.push(Cmd::Save);
    h.run_steps(3);
    let file = std::fs::read(FILE).unwrap();
    let dark = color(&h, [0.0; 3]);
    assert_eq!(dark, [0, 0, 0], "the level's own light");
    h.get_by_label("Level lights").click();
    h.run_steps(3);
    assert!(!h.state().scene_view.choice.level_lights);
    let lit = color(&h, [0.0; 3]);
    assert!(
        lit.iter().all(|c| *c > 40),
        "under the view's light: {lit:?}"
    );
    untouched(&h, &file);
    press(&mut h, egui::Key::L);
    assert_eq!(color(&h, [0.0; 3]), dark);
    untouched(&h, &file);
    drop(h);
    leave_temp_project(&repo);
}

/// With the pins off, an empty entity shows its pin and takes a click only
/// while it is selected.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_pins_switch_hides_what_draws_nothing_but_what_is_selected() {
    let a = Entity::new("a").at([-1.5, 0.5, 0.0]);
    let b = Entity::new("b").at([1.5, 0.5, 0.0]);
    let Some((mut h, _tmp, repo)) = editor(vec![a, b]) else {
        return;
    };
    let file = std::fs::read(FILE).unwrap();
    h.state_mut().cmds.push(Cmd::Select(None));
    h.run_steps(3);
    let (at_a, at_b) = (
        on_screen(&h, [-1.5, 0.5, 0.0]),
        on_screen(&h, [1.5, 0.5, 0.0]),
    );
    // (The pointer out of the view: nothing is under it.)
    h.hover_at(Pos2::new(5.0, 5.0));
    h.run_steps(2);
    let (shown_a, shown_b) = (around(&mut h, at_a), around(&mut h, at_b));
    h.get_by_label("Pins").click();
    h.run_steps(3);
    h.hover_at(Pos2::new(5.0, 5.0));
    h.run_steps(2);
    let (none_a, none_b) = (around(&mut h, at_a), around(&mut h, at_b));
    assert!(shown_a != none_a && shown_b != none_b, "the pins are gone");
    assert_eq!(click_at(&mut h, at_a), None, "and take no click");
    h.state_mut().cmds.push(Cmd::Select(Some(vec![1])));
    h.hover_at(Pos2::new(5.0, 5.0));
    h.run_steps(5);
    assert!(around(&mut h, at_b) != none_b, "the selected one shows");
    assert!(around(&mut h, at_a) == none_a, "the other does not");
    untouched(&h, &file);
    press(&mut h, egui::Key::I);
    assert!(h.state().scene_view.choice.pins);
    assert_eq!(click_at(&mut h, at_a).as_deref(), Some("a"));
    untouched(&h, &file);
    drop(h);
    leave_temp_project(&repo);
}

/// The editor on a scene of these entities, the camera left where it opens it.
fn opened(entities: Vec<Entity>) -> Option<Window> {
    let mut scene = Scene::new("kept");
    scene.entities = entities;
    let size = egui::vec2(1600.0, 1000.0);
    let mut opened = temp_project_app_timed(size, 1.0 / 60.0, |_, to| {
        std::fs::write(to.join(FILE), scene.to_ron()).unwrap();
    })?;
    opened.0.state_mut().cmds.push(Cmd::OpenScene(FILE.into()));
    opened.0.run_steps(4);
    assert_eq!(opened.0.state().doc.scene.name, "kept");
    Some(opened)
}

/// Both switches are the project's: the editor a person starts has them again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_switches_are_remembered_by_the_project() {
    let _person = Person::is_there();
    let Some((mut h, _tmp, repo)) = opened(vec![cube("cube", [0.0; 3])]) else {
        return;
    };
    let file = std::fs::read(FILE).unwrap();
    h.get_by_label("Level lights").click();
    h.run_steps(2);
    h.get_by_label("Pins").click();
    h.run_steps(3);
    untouched(&h, &file);
    drop(h);
    let size = egui::vec2(1600.0, 1000.0);
    let mut again = Harness::builder()
        .with_size(size)
        .wgpu()
        .build_eframe(|cc| App::new(cc));
    again.run_steps(4);
    let choice = again.state().scene_view.choice;
    assert!(!choice.level_lights && !choice.pins, "{choice:?}");
    assert_eq!(std::fs::read(FILE).unwrap(), file);
    drop(again);
    leave_temp_project(&repo);
}

/// The pixels of the view under its bar (and whatever tip hangs from it), with
/// the pointer away from it.
fn marks(h: &mut Harness<'static, App>) -> Vec<[u8; 4]> {
    h.hover_at(Pos2::new(5.0, 5.0));
    h.run_steps(3);
    let view = scene_proj(h).rect;
    let image = h.render().expect("a rendered frame");
    let xs = view.left() as u32..view.right() as u32;
    let ys = view.top() as u32 + 90..view.bottom() as u32;
    let each = ys.flat_map(|y| xs.clone().map(move |x| (x, y)));
    each.map(|(x, y)| image.get_pixel(x, y).0).collect()
}

fn differing(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// On a generated level of ten thousand entities the pins go, and come back as
/// they were.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_pins_of_a_large_level_go_and_come_back() {
    let Some((mut h, _tmp, repo)) = large(10_000, 1) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::OpenScene(LARGE.into()));
    h.run_steps(4);
    settle(&mut h);
    let file = std::fs::read(LARGE).unwrap();
    // The whole level in view, from above one side of it.
    let items = &h.state().resolved.items;
    assert!(items.len() >= 9_000, "{} items", items.len());
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for item in items {
        let p = crate::gizmo::translation(&item.matrix);
        for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
    }
    let [x, y, z] = [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5);
    let by = (hi[0] - lo[0]).max(hi[2] - lo[2]);
    let eye = Vec3::new(x, y + by, z - by);
    let cam = &mut h.state_mut().scene_view.cam;
    cam.look_from(eye, Vec3::new(x, y, z));
    *cam = cam.settled();
    settle(&mut h);
    let shown = marks(&mut h);
    h.get_by_label("Pins").click();
    h.run_steps(3);
    let hidden = marks(&mut h);
    let changed = differing(&shown, &hidden);
    assert!(changed > 1_000, "the pins of the level are gone: {changed}");
    h.get_by_label("Pins").click();
    h.run_steps(3);
    let again = marks(&mut h);
    assert_eq!(differing(&shown, &again), 0, "and back as they were");
    untouched_file(&h, LARGE, &file);
    drop(h);
    leave_temp_project(&repo);
}
