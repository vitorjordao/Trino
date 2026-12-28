//! Particle effects and cameras on entities (issue #339): made, edited and
//! undone from the menus and the Inspector, the effects playing in the views,
//! and the Scene view looking through a camera. What a view shows is held to
//! its picture.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui::{self, Modifiers, Pos2, Rect, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use trino_core::{HwTier, Vec3};
use trino_platform_pc::SimProfile;
use trino_scene::{CameraComponent, Entity, ParticlesComponent};

use crate::app::{App, Cmd, Tab};
use crate::panels::assets::AssetTab;
use crate::theme::icon;
use crate::ui_tests::{click, evidence, find, leave_temp_project, pick, set_value, wait_for};
use crate::ui_tests_materials::drag_tile;
use crate::ui_tests_shell::scene_proj;
use crate::ui_tests_tools::{crate_at, editor, no_errors, select};

const WIDE: Vec2 = Vec2::new(1600.0, 1000.0);

fn entity(h: &Harness<'static, App>, name: &str) -> Entity {
    let scene = &h.state().doc.scene;
    scene.get(&find(scene, name)).unwrap().clone()
}

fn alive(h: &Harness<'static, App>) -> usize {
    h.state().scene_view.particles_alive()
}

fn undo(h: &mut Harness<'static, App>) {
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
}

/// Where two pictures of a view `w` pixels wide differ by more than a shade.
fn changed(a: &[u8], b: &[u8], w: u32) -> Option<Rect> {
    let mut out: Option<Rect> = None;
    for (i, (a, b)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
    {
        if (0..3).any(|k| a[k].abs_diff(b[k]) > 24) {
            let at = Pos2::new((i as u32 % w) as f32, (i as u32 / w) as f32);
            let here = Rect::from_min_max(at, at);
            out = Some(out.map_or(here, |r| r.union(here)));
        }
    }
    out
}

/// An effect added in the Inspector plays in the Scene view, where the entity
/// is and as large in either projection; the toolbar holds it back, a scene
/// without one is drawn once.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_entitys_effect_plays_in_the_views() {
    let fire = Entity::new("fire").at([2.0, 0.5, 0.0]);
    let all = vec![crate_at("box", [-1.0, 0.0, 0.0]), fire];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    h.run_steps(4);
    let drawn = h.state().scene_view.stats.renders;
    let still = h.state().scene_view.pixels();
    h.run_steps(5);
    assert_eq!(h.state().scene_view.stats.renders, drawn, "nothing plays");
    let before = h.state().doc.scene.clone();

    select(&mut h, &["fire"]);
    click(&mut h, "Add component");
    h.get_by_label(&format!("{}  Particle effect", icon::SPARKLE))
        .click_accesskit();
    h.run_steps(3);
    let added = ParticlesComponent::new("particles/campfire");
    assert_eq!(entity(&h, "fire").particles, Some(added.clone()));
    h.run_steps(20);
    assert!(alive(&h) > 10, "{}", alive(&h));
    assert!(h.state().scene_view.stats.renders >= drawn + 20);
    evidence(&mut h, "effect-in-the-scene-view.png");

    // Where it is and how tall, in perspective and near-orthographic.
    let mut tall = [0.0; 2];
    for (i, ortho) in [false, true].into_iter().enumerate() {
        h.state_mut().scene_view.cam.ortho = ortho;
        h.run_steps(12);
        let view = &h.state().scene_view;
        let playing = view.pixels();
        let w = view.internal_size().0;
        let p = scene_proj(&h);
        let foot = p.project(Vec3::new(2.0, 0.5, 0.0)).unwrap() - p.rect.min;
        click(&mut h, "Play effects");
        h.run_steps(3);
        assert_eq!(alive(&h), 0, "held back");
        let without = h.state().scene_view.pixels();
        let seen = changed(&without, &playing, w).expect("it shows");
        let foot = Pos2::new(foot.x, foot.y);
        assert!(seen.expand(4.0).contains(foot), "{seen:?} {foot:?}");
        assert!(seen.height() < 0.5 * p.rect.height(), "{seen:?}");
        tall[i] = seen.height();
        click(&mut h, "Play effects");
        h.run_steps(12);
        assert!(alive(&h) > 10);
    }
    assert!((tall[0] / tall[1] - 1.0).abs() < 0.35, "{tall:?}");
    h.state_mut().scene_view.cam.ortho = false;

    // Held back, the scene is as it was, and it is drawn once.
    click(&mut h, "Play effects");
    h.run_steps(4);
    assert_eq!(h.state().scene_view.pixels(), still);
    // (The selection glows for a while of real time.)
    wait_for(&mut h, "the glow to end", |app| !app.scene_view.flashing());
    h.run_steps(2);
    let drawn = h.state().scene_view.stats.renders;
    h.run_steps(5);
    let view = &h.state().scene_view;
    assert_eq!(view.stats.renders, drawn, "{}", view.drawn_for);
    // Without the animations it does not play either; the button starts both.
    h.state_mut().animate = false;
    click(&mut h, "Play effects");
    h.run_steps(3);
    assert!(h.state().animate && h.state().effects && alive(&h) > 0);

    // Another effect, and one that waits for the game.
    pick(&mut h, "Effect", "particles/campfire-smoke");
    let smoke = ParticlesComponent::new("particles/campfire-smoke");
    assert_eq!(entity(&h, "fire").particles, Some(smoke.clone()));
    click(&mut h, "Starts playing");
    h.run_steps(80);
    let waits = ParticlesComponent {
        playing: false,
        ..smoke.clone()
    };
    assert_eq!(entity(&h, "fire").particles, Some(waits));
    assert_eq!(alive(&h), 0);
    for want in [Some(smoke), Some(added), None] {
        undo(&mut h);
        assert_eq!(entity(&h, "fire").particles, want);
    }
    assert_eq!(h.state().doc.scene, before);
    assert_eq!(alive(&h), 0);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The Game view plays them too, as many as its console has.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_game_view_plays_a_consoles_share() {
    let fires = (0..3).map(|i| {
        let at = [i as f32, 0.5, 0.0];
        let mut e = Entity::new(format!("fire-{i}")).at(at);
        e.particles = Some(ParticlesComponent::new("particles/campfire"));
        e
    });
    let Some((mut h, _tmp, repo)) = editor(fires.collect(), WIDE) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(4);
    let most = |h: &mut Harness<'static, App>, profile| {
        let app = h.state_mut();
        app.game_view
            .set_profile_tier(profile, HwTier::Base, &app.project);
        h.run_steps(5);
        let step = |_| {
            h.run_steps(1);
            h.state().game_view.particles_alive()
        };
        (0..40).map(step).max().unwrap()
    };
    let pc = most(&mut h, SimProfile::Native);
    let n64 = most(&mut h, SimProfile::N64);
    // `campfire.particles.ron`: at most 40 each, 24 on the N64.
    assert!(n64 > 0 && n64 <= 3 * 24, "{n64}");
    assert!(pc > n64 && pc <= 3 * 40, "{pc} against {n64}");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// An effect dragged from Assets into the Scene view is an entity that plays
/// it, where it was dropped.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn an_effect_is_dropped_into_the_scene() {
    let all = vec![crate_at("box", [-1.0, 0.0, 0.0])];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Assets));
    h.state_mut().assets_tab = AssetTab::Particles;
    h.run_steps(4);
    let to = scene_proj(&h).project(Vec3::new(1.5, 0.0, -1.0)).unwrap();
    drag_tile(&mut h, "campfire-smoke", to, Modifiers::NONE);
    let made = entity(&h, "campfire-smoke");
    let smoke = ParticlesComponent::new("particles/campfire-smoke");
    assert_eq!(made.particles, Some(smoke));
    assert_eq!(made.transform.pos, [1.5, 0.0, -1.0]);
    undo(&mut h);
    assert_eq!(h.state().doc.scene.entities.len(), 1);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// What the two components add to the window fits a small one as well: their
/// sections, the toolbar's effects button, the bar of a view through a camera
/// and the selected camera's picture.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_new_widgets_fit_a_small_window() {
    use crate::layout_audit::{assert_clean, widgets};
    for size in [Vec2::new(960.0, 600.0), Vec2::new(1600.0, 940.0)] {
        let mut both = crate::panels::hierarchy::new_camera([0.0, 0.8, -4.0]);
        both.camera.as_mut().unwrap().far = Some(9.0);
        both.particles = Some(ParticlesComponent::new("particles/campfire"));
        let all = vec![crate_at("near", [0.0, 0.0, 0.0]), both];
        let Some((mut h, _tmp, repo)) = editor(all, size) else {
            return;
        };
        select(&mut h, &["camera"]);
        let look = format!("{} Look through", icon::EYE);
        for label in [
            "Starts playing",
            "Camera field of view",
            "Camera far",
            &look,
        ] {
            h.get_by_label(label).scroll_to_me();
            h.run_steps(3);
            assert_clean(&mut h, size, true, &format!("{size:?}, at {label}"));
            let all = widgets(&h, Some(&h.ctx));
            let seen = |w: &&crate::layout_audit::Widget| w.label == label;
            let area = all.iter().find(seen).map(|w| w.visible.area());
            assert!(area > Some(0.0), "{size:?}: {label} is not on the screen");
        }
        click(&mut h, &look);
        h.run_steps(4);
        h.get_by_label_contains("Looking through camera");
        evidence(&mut h, &format!("look-through-{}.png", size.x));
        assert_clean(&mut h, size, true, &format!("{size:?}, through a camera"));
        no_errors(&h);
        leave_temp_project(&repo);
    }
}

/// A camera made, edited and undone; the Scene view through it shows what it
/// sees, with its roll and its `far`, follows its edits, and is the view's own
/// again, from there, once it is moved.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_scene_view_looks_through_a_camera() {
    let near = crate_at("near", [0.0, 0.0, 0.0]);
    let far = crate_at("far", [3.0, 0.4, 8.0]);
    let Some((mut h, _tmp, repo)) = editor(vec![near, far], WIDE) else {
        return;
    };
    let before = h.state().doc.scene.clone();
    let mut made = crate::panels::hierarchy::new_camera([0.0, 0.0, -4.0]);
    made.transform.pos[1] = 0.8;
    h.state_mut().cmds.push(Cmd::Create {
        parent: None,
        entity: Box::new(made),
    });
    h.run_steps(4);
    let camera = |h: &Harness<'static, App>| entity(h, "camera").camera.unwrap();
    assert_eq!(camera(&h), CameraComponent::default());
    set_value(&mut h, "Camera field of view", 50.0);
    assert_eq!(camera(&h).fov, 50.0);
    click(&mut h, "Camera has a far");
    assert_eq!(camera(&h).far, Some(100.0));

    h.get_by_label(&format!("{} Look through", icon::EYE))
        .click_accesskit();
    h.run_steps(4);
    let through = |h: &Harness<'static, App>| h.state().scene_view.through().map(<[_]>::to_vec);
    let path = find(&h.state().doc.scene, "camera");
    assert_eq!(through(&h), Some(path.clone()));
    h.get_by_label_contains("Looking through camera");
    evidence(&mut h, "look-through.png");
    // The picture is the one the engine draws from there.
    let view = |h: &Harness<'static, App>| h.state().scene_view.pixels();
    let by_the_core = |h: &Harness<'static, App>, p: Vec3| {
        let item = h.state().resolved.camera("camera").unwrap();
        let (w, ih) = h.state().scene_view.internal_size();
        let whole = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, ih as f32));
        let proj = crate::gizmo::Proj::new(&item.1.at(&item.0.matrix), (w, ih), whole);
        let at = proj.project(p).unwrap();
        (at.y as usize * w as usize + at.x as usize) * 4
    };
    let (front, back) = (Vec3::new(0.0, 0.5, -0.5), Vec3::new(3.0, 1.0, 7.5));
    let is_crate = |px: &[u8], i: usize| px[i] > px[i + 2].saturating_add(20);
    let px = view(&h);
    assert!(is_crate(&px, by_the_core(&h, front)));
    assert!(is_crate(&px, by_the_core(&h, back)));

    // Past its `far` nothing is drawn; its roll turns the picture.
    set_value(&mut h, "Camera far", 9.0);
    let cut = view(&h);
    assert!(is_crate(&cut, by_the_core(&h, front)));
    assert!(!is_crate(&cut, by_the_core(&h, back)));
    let set = |h: &mut Harness<'static, App>, pos, rot| {
        let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
        e.transform.pos = pos;
        e.transform.set_rot(rot);
        h.run_steps(4);
    };
    set(&mut h, [0.0, 0.8, -4.0], [0.0, 0.0, 40.0]);
    assert!(is_crate(&view(&h), by_the_core(&h, front)));
    assert_ne!(view(&h), cut);
    // Its edits move the view with it.
    set(&mut h, [0.4, 1.5, -6.0], [10.0, 0.0, 0.0]);
    assert_eq!(through(&h), Some(path.clone()));
    assert!(is_crate(&view(&h), by_the_core(&h, front)));
    let eye = h.state().scene_view.cam.eye();
    assert!((eye - Vec3::new(0.4, 1.5, -6.0)).dot(eye - Vec3::new(0.4, 1.5, -6.0)) < 1e-4);

    // Moved, it is the view's own from there, and nothing of the scene moved.
    let scene = h.state().doc.scene.clone();
    let middle = scene_proj(&h).rect.center();
    h.hover_at(middle);
    h.run_steps(1);
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(6);
    assert_eq!(through(&h), None);
    let own = h.state().scene_view.cam.eye() - eye;
    assert!(own.dot(own) > 1e-3 && own.dot(own) < 4.0, "{own:?}");
    assert_eq!(h.state().doc.scene, scene);
    assert!(h.query_by_label_contains("Looking through").is_none());

    // The banner's own way back, and a camera that is gone.
    let look = |h: &mut Harness<'static, App>| {
        let to = Cmd::LookThrough(Some(path.clone()));
        h.state_mut().cmds.push(to);
        h.run_steps(3);
        assert!(through(h).is_some());
    };
    look(&mut h);
    h.state_mut().scene_view.look_through(None);
    h.run_steps(3);
    assert_eq!(through(&h), None);
    look(&mut h);
    let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
    e.camera = None;
    h.run_steps(3);
    assert_eq!(through(&h), None);
    // (An entity with none says so.)
    h.state_mut().cmds.push(Cmd::LookThrough(Some(vec![0])));
    h.run_steps(3);
    assert_eq!(h.state().log.counts().1, 1);

    for _ in 0..8 {
        undo(&mut h);
    }
    assert_eq!(h.state().doc.scene, before);
    leave_temp_project(&repo);
}

/// The selected camera's picture is in the corner of the Scene view: what the
/// view shows through it. It is drawn with the view and not by itself, and a
/// click on it selects nothing behind it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_selected_camera_has_a_picture() {
    let mut camera = crate::panels::hierarchy::new_camera([0.0, 0.0, -4.0]);
    camera.transform.pos[1] = 0.8;
    camera.camera.as_mut().unwrap().far = Some(9.0);
    let all = vec![
        crate_at("near", [0.0, 0.0, 0.0]),
        crate_at("far", [3.0, 0.4, 8.0]),
        camera,
    ];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    let picture = |h: &Harness<'static, App>| h.state().scene_view.camera_picture();
    assert!(picture(&h).is_none(), "nothing is selected");
    let alone = h.state().scene_view.pixels();
    select(&mut h, &["near"]);
    assert!(picture(&h).is_none(), "it is no camera");

    select(&mut h, &["camera"]);
    h.run_steps(3);
    evidence(&mut h, "camera-picture.png");
    let (small, w) = picture(&h).expect("a picture");
    // (What was just selected glows for a while, by the clock.)
    std::thread::sleep(std::time::Duration::from_millis(700));
    h.run_steps(2);
    // The view's own is the same with it.
    assert_eq!(h.state().scene_view.pixels(), alone);
    let drawn = h.state().scene_view.stats.renders;
    h.run_steps(5);
    assert_eq!(h.state().scene_view.stats.renders, drawn, "drawn once");

    // Held to the core's projection, point by point.
    let at = |h: &Harness<'static, App>, p: Vec3| {
        let item = h.state().resolved.camera("camera").unwrap();
        let size = (w as u32, (small.len() / 4 / w) as u32);
        let whole = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, size.1 as f32));
        let proj = crate::gizmo::Proj::new(&item.1.at(&item.0.matrix), size, whole);
        let at = proj.project(p).unwrap();
        (at.y as usize * w + at.x as usize) * 4
    };
    let is_crate = |px: &[u8], i: usize| px[i] > px[i + 2].saturating_add(20);
    assert!(is_crate(&small, at(&h, Vec3::new(0.0, 0.5, -0.5))));
    let back = at(&h, Vec3::new(3.0, 1.0, 7.5));
    assert!(!is_crate(&small, back), "past its far");
    let path = find(&h.state().doc.scene, "camera");
    // (Three in a row: a picture left as it was shows in one of them.)
    for far in [None, Some(9.0), None] {
        let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
        e.camera.as_mut().unwrap().far = far;
        h.run_steps(3);
        let seen = is_crate(&picture(&h).unwrap().0, back);
        assert_eq!(seen, far.is_none(), "it follows edits");
    }

    // In a window of another size it is another picture, and that is shown.
    let shown = |h: &Harness<'static, App>| h.state().scene_view.camera_texture().unwrap();
    assert_eq!(usize::from(shown(&h).0), w);
    h.set_size(Vec2::new(1300.0, 900.0));
    h.run_steps(4);
    let (_, narrow) = picture(&h).expect("there is room for it");
    assert!(narrow < w && usize::from(shown(&h).0) == narrow);
    h.set_size(WIDE);
    h.run_steps(4);

    // A click on it is not one on the scene; its button looks through.
    let place = crate::carried::picture_place(scene_proj(&h).rect).unwrap();
    h.hover_at(place.center());
    h.run_steps(1);
    h.drag_at(place.center());
    h.run_steps(1);
    h.drop_at(place.center());
    h.run_steps(3);
    assert_eq!(h.state().doc.selected, Some(path.clone()));
    let button = place.right_top() + Vec2::new(-18.0, 12.0);
    h.hover_at(button);
    h.run_steps(1);
    h.drag_at(button);
    h.run_steps(1);
    h.drop_at(button);
    h.run_steps(4);
    assert_eq!(h.state().scene_view.through(), Some(&path[..]));
    assert!(picture(&h).is_none(), "the view is its picture");
    no_errors(&h);
    leave_temp_project(&repo);
}
