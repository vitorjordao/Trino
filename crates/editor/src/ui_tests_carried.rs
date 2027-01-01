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

/// The entity whose camera the Scene view looks through.
fn through(h: &Harness<'static, App>) -> Option<Vec<usize>> {
    h.state().scene_view.through().map(|t| t.path.clone())
}

fn cmd(h: &mut Harness<'static, App>, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(4);
}

/// Look through the first camera of the entity named `name`.
fn look(h: &mut Harness<'static, App>, name: &str) {
    let path = find(&h.state().doc.scene, name);
    cmd(h, Cmd::LookThrough(Some((path.clone(), 0))));
    assert_eq!(through(h), Some(path));
}

/// The button pressed and let go at `at`, as often as `times`, quick enough
/// for two to be a double click.
fn press_at(h: &mut Harness<'static, App>, at: Pos2, times: usize) {
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(2);
    // (`Harness::event` gives each a frame of its own, and here a frame is a
    // quarter of a second.)
    for _ in 0..times {
        let events = [true, false].map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.input_mut().events.extend(events);
    }
    h.run_steps(4);
}

/// How many lines the Console has: where a step's own begin.
fn lines(h: &Harness<'static, App>) -> usize {
    h.state().log.entries.len()
}

/// What the Console got after its first `from` lines. (Not only the last one:
/// on a slow machine the watcher's news of a file written here comes in the
/// middle of a later step.)
fn said_since(h: &Harness<'static, App>, from: usize) -> Vec<String> {
    let since = h.state().log.entries.iter().skip(from);
    since.map(|e| e.text.clone()).collect()
}

/// Where the camera of `name` has `p`, in a picture of this size.
fn seen_at(h: &Harness<'static, App>, name: &str, (w, tall): (u32, u32), p: Vec3) -> usize {
    let item = h.state().resolved.camera(name).unwrap();
    let whole = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, tall as f32));
    let proj = crate::gizmo::Proj::new(&item.1.at(&item.0.matrix), (w, tall), whole);
    let at = proj.project(p).unwrap();
    (at.y as usize * w as usize + at.x as usize) * 4
}

/// Is this pixel a crate's? (Its wood is far redder than the background.)
fn is_crate(px: &[u8], i: usize) -> bool {
    px[i] > px[i + 2].saturating_add(20)
}

/// A camera a little over the floor that looks along +Z.
fn camera_at(name: &str, pos: [f32; 3], far: Option<f32>) -> Entity {
    let mut e = Entity::new(name).at(pos);
    e.camera = Some(CameraComponent {
        fov: 50.0,
        far,
        ..Default::default()
    });
    e
}

/// The edges the Scene view painted this frame of what cameras see.
fn camera_edges(h: &Harness<'static, App>) -> usize {
    let color = crate::theme::c::CAMERA.gamma_multiply(0.8);
    let of = |s: &&egui::epaint::ClippedShape| matches!(&s.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == color);
    h.output().shapes.iter().filter(of).count()
}

/// Whether the Scene view has `glyph` where the entity named `name` is.
fn pinned(h: &Harness<'static, App>, name: &str, glyph: &str) -> bool {
    let of = |i: &&trino_scene::DrawItem| i.name == name;
    let item = h.state().resolved.items.iter().find(of).unwrap();
    let at = item.matrix.transform_point(Vec3::ZERO);
    let at = scene_proj(h).project(at).unwrap();
    h.output().shapes.iter().any(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == glyph => {
            (t.pos + t.galley.size() * 0.5).distance(at) < 2.0
        }
        _ => false,
    })
}

/// Where two pictures of a view `w` pixels wide differ by more than a shade.
fn changed(a: &[u8], b: &[u8], w: u32) -> Option<Rect> {
    let mut out: Option<Rect> = None;
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    for (i, (a, b)) in a.iter().zip(b).enumerate() {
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
    // One in a folder: a `/` in a name would be another level of the tree.
    let made = crate::panels::hierarchy::new_effect("fx/torch", [0.0; 3]);
    assert_eq!(made.name, "torch");
    assert_eq!(made.particles.unwrap().effect, "particles/fx/torch");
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
    // (The first has no room for the picture, the second just has.)
    for (size, picture) in [
        (Vec2::new(960.0, 600.0), false),
        (Vec2::new(1280.0, 720.0), true),
        (Vec2::new(1600.0, 940.0), true),
    ] {
        let mut both = crate::panels::hierarchy::new_camera([0.0, 0.8, -4.0]);
        both.camera.as_mut().unwrap().far = Some(9.0);
        both.particles = Some(ParticlesComponent::new("particles/campfire"));
        let all = vec![crate_at("near", [0.0, 0.0, 0.0]), both];
        let Some((mut h, _tmp, repo)) = editor(all, size) else {
            return;
        };
        select(&mut h, &["camera"]);
        let shown = h.state().scene_view.camera_picture().is_some();
        assert_eq!(shown, picture, "{size:?}");
        evidence(&mut h, &format!("camera-picture-{}.png", size.x));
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
        // The picture's button, all of it in the view.
        let view = scene_proj(&h).rect;
        let all = widgets(&h, Some(&h.ctx));
        let eyes = all.iter().filter(|w| w.label == "Look through this camera");
        let inside: Vec<_> = eyes.filter(|w| view.intersects(w.rect)).collect();
        let whole = |w: &&crate::layout_audit::Widget| w.visible == w.rect;
        let count = inside.iter().filter(|w| whole(w)).count();
        assert_eq!(count, usize::from(picture), "{size:?}: {inside:?}");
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
    let path = find(&h.state().doc.scene, "camera");
    assert_eq!(through(&h), Some(path.clone()));
    h.get_by_label_contains("Looking through camera");
    evidence(&mut h, "look-through.png");
    // The picture is the one the engine draws from there.
    let view = |h: &Harness<'static, App>| h.state().scene_view.pixels();
    let by_the_core = |h: &Harness<'static, App>, p: Vec3| {
        seen_at(h, "camera", h.state().scene_view.internal_size(), p)
    };
    let (front, back) = (Vec3::new(0.0, 0.5, -0.5), Vec3::new(3.0, 1.0, 7.5));
    let px = view(&h);
    assert!(is_crate(&px, by_the_core(&h, front)));
    assert!(is_crate(&px, by_the_core(&h, back)));

    // Past its `far` nothing is drawn; its roll turns the picture.
    set_value(&mut h, "Camera far", 9.0);
    let cut = view(&h);
    assert!(is_crate(&cut, by_the_core(&h, front)));
    assert!(!is_crate(&cut, by_the_core(&h, back)));
    // ... nor picked, by a click or a box.
    let there = |h: &Harness<'static, App>, p: Vec3| {
        let proj = scene_proj(h);
        let (w, i) = (proj.rect.width() as usize, by_the_core(h, p) / 4);
        proj.rect.min + Vec2::new((i % w) as f32, (i / w) as f32)
    };
    let (at_front, at_back) = (there(&h, front), there(&h, back));
    for (far, at, want) in [
        (9.0, at_back, None),
        (9.0, at_front, Some(vec![0])),
        (100.0, at_back, Some(vec![1])),
    ] {
        let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
        e.camera.as_mut().unwrap().far = Some(far);
        h.run_steps(3);
        press_at(&mut h, at, 1);
        assert_eq!(h.state().doc.sel.active().cloned(), want, "far {far}");
        let doc = &mut h.state_mut().doc;
        doc.select_only(None);
        h.run_steps(2);
        let corner = scene_proj(&h).rect.left_top() + Vec2::new(4.0, 120.0);
        crate::ui_tests_tools::drag(&mut h, &[corner, at + Vec2::splat(60.0)]);
        let boxed = h.state().doc.selection();
        assert_eq!(boxed.contains(&vec![1]), far > 9.0, "far {far}: {boxed:?}");
    }
    let e = h.state_mut().doc.scene.get_mut(&path).unwrap();
    e.camera.as_mut().unwrap().far = Some(9.0);
    // (The Colliders view shows all there is: there a box takes it.)
    h.state_mut().scene_view.tools.look = crate::tools::Look::Colliders;
    cmd(&mut h, Cmd::Select(None));
    let from = at_back - Vec2::splat(90.0);
    crate::ui_tests_tools::drag(&mut h, &[from, at_back + Vec2::splat(60.0)]);
    let boxed = h.state().doc.selection();
    assert!(boxed.contains(&vec![1]), "{boxed:?}");
    h.state_mut().scene_view.tools.look = crate::tools::Look::Shaded;
    cmd(&mut h, Cmd::Select(Some(path.clone())));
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
    assert_eq!(h.state().doc.followed(), None, "nothing to look for");
    let own = h.state().scene_view.cam.eye() - eye;
    assert!(own.dot(own) > 1e-3 && own.dot(own) < 4.0, "{own:?}");
    assert_eq!(h.state().doc.scene, scene);
    assert!(h.query_by_label_contains("Looking through").is_none());

    for _ in 0..12 {
        undo(&mut h);
    }
    assert_eq!(h.state().doc.scene, before);
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Every way to look through a camera and back: the Inspector's button, the
/// bar's X, a double click on the picture, from another tab. Back is the view
/// as it was, near-orthographic too, in its own scene; and what has no camera
/// to look through says why.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_view_goes_back_to_what_it_was() {
    let mut hidden = camera_at("hidden", [4.0, 1.0, -4.0], None);
    hidden.visible = false;
    let mut parent = crate_at("parent", [0.0, 0.0, 6.0]);
    parent.children = vec![camera_at("childs", [0.0, 2.0, 0.0], None)];
    let eye = camera_at("eye", [0.0, 0.8, -4.0], None);
    let all = vec![crate_at("near", [0.0, 0.0, 0.0]), eye, hidden, parent];
    let Some((mut h, tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    std::fs::write(
        tmp.path().join("scenes/other.scene.ron"),
        h.state().doc.scene.to_ron(),
    )
    .unwrap();
    let cam = |h: &Harness<'static, App>| {
        let cam = h.state().scene_view.cam;
        (cam.goal(), cam.ortho)
    };
    let glyph = |glyph: &str, text: &str| format!("{glyph} {text}");
    for ortho in [false, true] {
        h.state_mut().scene_view.cam.ortho = ortho;
        select(&mut h, &["eye"]);
        let own = cam(&h);
        let picture = h.state().scene_view.pixels();
        let seen = |h: &mut Harness<'static, App>, how: &str| {
            assert_eq!(through(h), Some(vec![1]), "{how}");
            assert!(!cam(h).1, "a camera is in perspective");
            assert_ne!(h.state().scene_view.pixels(), picture, "{how}");
        };
        let back = |h: &mut Harness<'static, App>, how: &str| {
            h.run_steps(3);
            assert_eq!(through(h), None, "{how}");
            assert_eq!(cam(h), own, "{how}, ortho {ortho}");
            assert!(h.query_by_label_contains("Looking through").is_none());
        };
        // The Inspector's button, both ways.
        click(&mut h, &glyph(icon::EYE, "Look through"));
        h.run_steps(3);
        seen(&mut h, "the button");
        click(&mut h, &glyph(icon::X, "Stop looking through"));
        back(&mut h, "the button");
        // The picture in the corner, and the X of the bar.
        let place = crate::carried::picture_place(scene_proj(&h).rect).unwrap();
        press_at(&mut h, place.center(), 1);
        assert_eq!(through(&h), None, "one click is not two");
        press_at(&mut h, place.center(), 2);
        seen(&mut h, "a double click");
        // (Over the view, beside its text.)
        let bar = h.get_by_label_contains("Looking through eye").rect();
        let x = h
            .get_all_by_label(icon::X)
            .map(|n| n.rect())
            .find(|r| r.y_range().contains(bar.center().y) && r.min.x > bar.min.x)
            .expect("the bar's X");
        press_at(&mut h, x.center(), 1);
        back(&mut h, "the X");
    }
    h.state_mut().scene_view.cam.ortho = false;

    // A flight that goes on by itself for a moment ends there.
    let was = h.state().scene_view.cam;
    let ahead = Vec3::new(0.0, 0.0, 1.0);
    h.state_mut().scene_view.cam.fly_step(ahead, 0.25, true);
    look(&mut h, "eye");
    h.run_steps(6);
    assert_eq!(through(&h), Some(vec![1]), "it flew away");
    cmd(&mut h, Cmd::LookThrough(None));
    h.state_mut().scene_view.cam = was;

    // From another camera it goes back to the view's own, not to the first.
    let own = cam(&h);
    look(&mut h, "eye");
    look(&mut h, "childs");
    cmd(&mut h, Cmd::LookThrough(None));
    assert_eq!(cam(&h), own);
    // Asked for while the Game view is over it, it comes forward.
    cmd(&mut h, Cmd::FocusTab(Tab::Game));
    let front = |h: &Harness<'static, App>| {
        let (scene, game) = (&h.state().scene_view, &h.state().game_view);
        (scene.shown(&h.ctx), game.shown(&h.ctx))
    };
    assert_eq!(front(&h), (false, true));
    look(&mut h, "eye");
    assert_eq!(front(&h), (true, false));
    // Moved while the Game view is over it, it is the view's own at once: an
    // entity aligned with it goes where the view goes, not to the camera.
    cmd(&mut h, Cmd::FocusTab(Tab::Game));
    let to = vec![0];
    for c in [
        Cmd::Select(Some(to.clone())),
        Cmd::Focus(to),
        Cmd::AlignWithView,
    ] {
        cmd(&mut h, c);
    }
    let at = entity(&h, "near").transform.pos;
    undo(&mut h);
    cmd(&mut h, Cmd::LookThrough(None));
    cmd(&mut h, Cmd::FocusTab(Tab::Scene));
    h.run_steps(20);
    assert_eq!(through(&h), None);
    let off = h.state().scene_view.cam.eye() - Vec3::new(at[0], at[1], at[2]);
    assert!(off.dot(off) < 1e-3, "{off:?}");
    assert!((at[2] + 4.0).abs() > 0.5, "the camera's place: {at:?}");
    h.state_mut().scene_view.cam = was;
    look(&mut h, "eye");

    // Another scene has no part in it, and this one its own view when its
    // tab comes back; a prefab opened from it neither.
    cmd(&mut h, Cmd::OpenScene("scenes/other.scene.ron".into()));
    assert_eq!(h.state().doc.scene.entities.len(), 4);
    assert_eq!(through(&h), None);
    cmd(&mut h, Cmd::SwitchScene(0));
    assert_eq!((through(&h), cam(&h)), (None, own));
    look(&mut h, "eye");
    let prefab = h.state().lib.prefabs.keys().next().unwrap().clone();
    cmd(&mut h, Cmd::EditPrefab(prefab));
    assert_eq!(through(&h), None);
    cmd(&mut h, Cmd::ExitPrefab);
    assert_eq!((through(&h), cam(&h)), (None, own));
    no_errors(&h);

    // A parent has not its child's camera; a hidden camera says it is hidden.
    for (name, why) in [("parent", "no such camera"), ("hidden", "hidden is hidden")] {
        let path = find(&h.state().doc.scene, name);
        let from = lines(&h);
        cmd(&mut h, Cmd::LookThrough(Some((path, 0))));
        assert_eq!(through(&h), None, "{name}");
        let said = said_since(&h, from);
        assert!(said.iter().any(|t| t.contains(why)), "{name}: {said:?}");
    }
    assert_eq!(h.state().log.counts().1, 2);
    leave_temp_project(&repo);
}

/// The view through a camera goes with it through every edit that moves it in
/// the tree, or leaves it and says why. It is never through another.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_view_goes_where_its_camera_goes() {
    let all = vec![
        crate_at("first", [0.0, 0.0, 0.0]),
        camera_at("eye", [0.0, 1.0, -4.0], None),
        camera_at("eye", [9.0, 1.0, -4.0], None),
        crate_at("last", [3.0, 0.0, 3.0]),
    ];
    let Some((mut h, tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    // Two of one name, and an instance of a prefab with two.
    let mut root = Entity::new("rig");
    root.children = vec![
        camera_at("front", [0.0, 0.0, 0.0], None),
        camera_at("back", [5.0, 0.0, 0.0], None),
    ];
    let prefab = trino_scene::Prefab::new(root);
    std::fs::write(tmp.path().join("prefabs/rig.prefab.ron"), prefab.to_ron()).unwrap();
    h.state_mut()
        .lib
        .prefabs
        .insert("prefabs/rig".into(), prefab);
    let mut rig = Entity::new("rig").at([20.0, 1.0, 0.0]);
    rig.prefab = Some(trino_scene::PrefabInstance::new("prefabs/rig"));
    h.state_mut().doc.scene.entities.push(rig);
    h.run_steps(8);
    let x = |h: &Harness<'static, App>| h.state().scene_view.cam.eye().x;
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;

    // Through the first `eye`, whatever moves it.
    look(&mut h, "eye");
    assert!(near(x(&h), 0.0));
    let edits: [(&str, Cmd, &[usize]); 6] = [
        ("one before it duplicated", Cmd::Duplicate(vec![0]), &[2]),
        ("undone", Cmd::Undo, &[1]),
        ("one before it deleted", Cmd::Delete(vec![0]), &[0]),
        ("undone too", Cmd::Undo, &[1]),
        (
            "under another",
            Cmd::Reparent {
                from: vec![1],
                to: Some(vec![3]),
            },
            &[2, 0],
        ),
        ("and out again", Cmd::Undo, &[1]),
    ];
    for (what, edit, want) in edits {
        cmd(&mut h, edit);
        assert_eq!(through(&h).as_deref(), Some(want), "{what}");
        // (Under `last` it is moved with it: its numbers are the same.)
        let at = if want.len() == 2 { 3.0 } else { 0.0 };
        assert!(near(x(&h), at), "{what}: {}", x(&h));
    }
    h.state_mut().doc.scene.get_mut(&[1]).unwrap().name = "lens".into();
    h.run_steps(4);
    assert_eq!(through(&h), Some(vec![1]));
    h.get_by_label_contains("Looking through lens");
    undo(&mut h);
    h.get_by_label_contains("Looking through eye");
    let mut all = h.state().log.entries.iter();
    assert!(!all.any(|e| e.text.contains("no longer")), "nothing to say");
    // On its own camera, "Align with view" has nothing to do.
    let turned = [10.0, 20.0, 30.0];
    let e = h.state_mut().doc.scene.get_mut(&[1]).unwrap();
    e.transform.set_rot(turned);
    cmd(&mut h, Cmd::Select(Some(vec![1])));
    let scene = h.state().doc.scene.clone();
    cmd(&mut h, Cmd::AlignWithView);
    assert_eq!(h.state().doc.scene, scene);
    // On another entity it is the camera's, its roll too.
    cmd(&mut h, Cmd::Select(Some(vec![3])));
    cmd(&mut h, Cmd::AlignWithView);
    let t = entity(&h, "last").transform;
    let off = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max);
    assert!(off(t.angles(), turned) < 0.1, "{:?}", t.angles());
    assert!(off(t.pos, [0.0, 1.0, -4.0]) < 1e-3, "{:?}", t.pos);
    undo(&mut h);
    undo(&mut h);

    // Deleted, the view stays where it is and the Console says why; the other
    // `eye` is beside it, in its place in the tree.
    let from = lines(&h);
    cmd(&mut h, Cmd::Delete(vec![1]));
    assert_eq!(through(&h), None);
    assert!(near(x(&h), 0.0), "{}", x(&h));
    let why = said_since(&h, from);
    assert!(
        why.iter()
            .any(|t| t.contains("looking through eye") && t.contains("no longer in the scene")),
        "{why:?}"
    );
    undo(&mut h);
    assert_eq!(through(&h), None);
    // Hidden, too, while the Game view is over it.
    look(&mut h, "eye");
    cmd(&mut h, Cmd::FocusTab(Tab::Game));
    let from = lines(&h);
    h.state_mut().doc.scene.get_mut(&[1]).unwrap().visible = false;
    h.run_steps(3);
    assert_eq!(through(&h), None);
    let why = said_since(&h, from);
    assert!(why.iter().any(|t| t.contains("eye is hidden")), "{why:?}");
    undo(&mut h);

    // Deleted, and another like it made elsewhere in the same frame: two edits.
    cmd(&mut h, Cmd::Delete(vec![2]));
    look(&mut h, "eye");
    let mut other = h.state().doc.scene.entities[1].clone();
    other.transform.pos[0] = 7.0;
    let last = h.state().doc.scene.entities.len() - 1;
    let app = h.state_mut();
    app.cmds.push(Cmd::Delete(vec![1]));
    app.cmds.push(Cmd::Create {
        parent: Some(vec![1]),
        entity: Box::new(other),
    });
    h.run_steps(4);
    assert_eq!(entity(&h, "eye").transform.pos[0], 7.0);
    assert_eq!(through(&h), None);
    // One made in this frame can be looked through in it.
    let made = Box::new(camera_at("made", [40.0, 1.0, -4.0], None));
    let from = lines(&h);
    let app = h.state_mut();
    app.cmds.push(Cmd::Create {
        parent: None,
        entity: made,
    });
    app.cmds.push(Cmd::LookThrough(Some((vec![last], 0))));
    h.run_steps(4);
    let why = said_since(&h, from);
    assert_eq!(through(&h), Some(vec![last]), "{why:?}");
    assert!(near(x(&h), 40.0));
    for _ in 0..3 {
        undo(&mut h);
    }
    assert_eq!(h.state().doc.scene.entities.len(), last + 2);

    // Two equal in all there is, and one of them put elsewhere: the view does
    // not go on through the other without a word.
    let app = h.state_mut();
    app.doc.scene.entities[2] = app.doc.scene.entities[1].clone();
    h.run_steps(3);
    look(&mut h, "eye");
    let to = Some(vec![3]);
    let from = vec![1];
    let said_so = lines(&h);
    cmd(&mut h, Cmd::Reparent { from, to });
    assert_eq!(through(&h), None);
    let why = said_since(&h, said_so);
    assert!(
        why.iter()
            .any(|t| t.contains("looking through eye") && t.contains("told from another")),
        "{why:?}"
    );
    undo(&mut h);
    undo(&mut h);

    // A prefab left while the view is through its camera: the scene has its
    // own view back, and nothing to say of a camera.
    let view = |h: &Harness<'static, App>| h.state().scene_view.cam.goal();
    let (own, said_so) = (view(&h), lines(&h));
    cmd(&mut h, Cmd::EditPrefab("prefabs/rig".into()));
    look(&mut h, "back");
    assert_eq!(through(&h), Some(vec![0, 1]));
    cmd(&mut h, Cmd::ExitPrefab);
    assert_eq!((through(&h), view(&h)), (None, own));
    let since = said_since(&h, said_so);
    assert!(!since.iter().any(|t| t.contains("no longer")), "{since:?}");

    // The second camera of the prefab, by its name in the command palette.
    h.key_press_modifiers(Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    h.event(egui::Event::Text("camera: rig/rig/back".into()));
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(5);
    assert_eq!(through(&h), Some(vec![4]));
    assert!(near(x(&h), 25.0), "{}", x(&h));
    h.get_by_label_contains("Looking through back");
    // Selected, the instance has a picture of the first.
    cmd(&mut h, Cmd::Select(Some(vec![4])));
    assert!(h.state().scene_view.camera_picture().is_some());
    cmd(&mut h, Cmd::Delete(vec![0]));
    assert_eq!(through(&h), Some(vec![3]));
    assert!(near(x(&h), 25.0));
    // An instance made real has its cameras on others: it says so.
    cmd(&mut h, Cmd::Unpack(vec![3]));
    assert_eq!(through(&h), None);
    assert!(near(x(&h), 25.0));
    let all = &h.state().log.entries;
    assert!(all.iter().any(|e| {
        e.text
            .contains("through back: the entity has no such camera")
    }));
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Through a camera the picture is the game's: no grid, the scene's own fog,
/// only the rooms and the glows it sees, whatever the view's own projection.
/// The small picture has the same, with the effects, in every view mode.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn through_a_camera_the_picture_is_the_games() {
    use trino_scene::{FogDef, GlowComponent, VisComponent};
    let room = |name: &str, z: f32, child: Entity| {
        let mut e = Entity::new(name).at([0.0, 0.0, z]);
        e.vis = Some(VisComponent::Cell {
            size: [8.0, 8.0, 5.8],
            groups: Vec::new(),
            exterior: false,
            environment: None,
        });
        e.children = vec![child];
        e
    };
    // The camera is in the first room; no door leads to the second.
    let mut glow = Entity::new("glow").at([-1.5, 1.0, 4.5]);
    glow.glow = Some(GlowComponent {
        radius: 0.6,
        color: [255, 90, 40, 255],
        sprite: None,
        mode: trino_scene::GlowModeDef::Always,
    });
    let mut fire = Entity::new("fire").at([-1.2, 0.0, 0.5]);
    fire.particles = Some(ParticlesComponent::new("particles/campfire"));
    let all = vec![
        crate_at("near", [1.2, 0.0, 0.0]),
        room("here", 0.0, Entity::new("table")),
        room("there", 6.0, crate_at("next", [0.0, 0.0, 0.0])),
        camera_at("eye", [0.0, 0.8, -2.8], None),
        glow,
        fire,
    ];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    h.state_mut().animate = false;
    h.run_steps(3);
    let size = |h: &Harness<'static, App>| h.state().scene_view.internal_size();
    let view = |h: &Harness<'static, App>| h.state().scene_view.pixels();
    let at = |h: &Harness<'static, App>, p: [f32; 3]| {
        let i = seen_at(h, "eye", size(h), Vec3::new(p[0], p[1], p[2]));
        <[u8; 4]>::try_from(&view(h)[i..i + 4]).unwrap()
    };
    let (near, next, halo) = ([1.2, 0.5, -0.5], [0.0, 0.5, 5.5], [-1.5, 1.0, 4.5]);
    let empty = |h: &Harness<'static, App>| at(h, [0.0, 3.0, 5.0]);

    // The room it does not see is not drawn; with its walls gone, it is.
    let own = h.state().scene_view.cam;
    look(&mut h, "eye");
    assert!(is_crate(&at(&h, near), 0));
    assert_eq!(at(&h, next), empty(&h), "a room it does not see");
    // ... nor picked.
    let picked = |h: &mut Harness<'static, App>| {
        let (w, _) = size(h);
        let i = seen_at(h, "eye", size(h), Vec3::new(next[0], next[1], next[2])) / 4;
        let p = Vec2::new((i % w as usize) as f32, (i / w as usize) as f32);
        press_at(h, scene_proj(h).rect.min + p, 1);
        h.state().doc.sel.active().cloned()
    };
    assert_ne!(picked(&mut h), Some(vec![2, 0]));
    for i in [1, 2] {
        h.state_mut().doc.scene.get_mut(&[i]).unwrap().vis = None;
    }
    h.run_steps(3);
    assert!(is_crate(&at(&h, next), 0));
    assert_eq!(picked(&mut h), Some(vec![2, 0]));
    cmd(&mut h, Cmd::Select(None));
    // A glow past its `far` goes out, one before it does not.
    let far = |h: &mut Harness<'static, App>, far: Option<f32>| {
        let e = h.state_mut().doc.scene.get_mut(&[3]).unwrap();
        e.camera.as_mut().unwrap().far = far;
        h.run_steps(3);
    };
    let lit = at(&h, halo);
    assert!(lit[0] > empty(&h)[0] + 40, "{lit:?}");
    far(&mut h, Some(5.0));
    assert_eq!(at(&h, halo), empty(&h));
    // The wireframe has no edges past it either.
    let edges = |h: &mut Harness<'static, App>, look| {
        h.state_mut().scene_view.tools.look = look;
        h.run_steps(3);
        h.state().scene_view.wire_lines
    };
    use crate::tools::Look;
    let one = edges(&mut h, Look::Wireframe);
    far(&mut h, None);
    let two = h.state().scene_view.wire_lines;
    assert_eq!((one * 2, one > 0), (two, true));
    edges(&mut h, Look::Shaded);

    // It is the game's picture, whatever the view's own: the grid is the
    // view's, so is a fog pushed back as far as the view is, and so is the
    // projection.
    h.state_mut().doc.scene.environment_mut().fog = Some(FogDef {
        color: [20, 200, 40],
        near: 4.0,
        far: 7.0,
    });
    h.run_steps(3);
    // (The wood's dark lines show in it: it is the color's hue.)
    let is_fog = |px: [u8; 4]| px[1] > 60 && px[1] > px[0].saturating_mul(4);
    let game = view(&h);
    assert!(is_fog(at(&h, next)), "{:?}", at(&h, next));
    assert!(!is_fog(at(&h, near)));
    for (what, ortho, grid) in [("no grid", false, false), ("orthographic", true, true)] {
        cmd(&mut h, Cmd::LookThrough(None));
        let v = &mut h.state_mut().scene_view;
        assert_eq!(v.cam.goal(), own.goal());
        (v.cam.ortho, v.show_grid) = (ortho, grid);
        v.cam.zoom(-900.0);
        h.run_steps(20);
        look(&mut h, "eye");
        assert!(view(&h) == game, "{what}: another picture");
        cmd(&mut h, Cmd::LookThrough(None));
        let v = &mut h.state_mut().scene_view;
        (v.cam, v.show_grid) = (own, true);
        h.run_steps(3);
    }

    // The small picture: the scene's fog, and the effects as they play, in
    // each of the view's modes.
    select(&mut h, &["eye"]);
    let picture = |h: &Harness<'static, App>| {
        let (px, w) = h.state().scene_view.camera_picture().unwrap();
        let tall = px.len() / 4 / w;
        (px, (w as u32, tall as u32))
    };
    let (px, small) = picture(&h);
    let point = |h: &Harness<'static, App>, p: [f32; 3]| {
        seen_at(h, "eye", small, Vec3::new(p[0], p[1], p[2]))
    };
    let pixel = |px: &[u8], i: usize| <[u8; 4]>::try_from(&px[i..i + 4]).unwrap();
    let far = pixel(&px, point(&h, next));
    assert!(is_fog(far), "{far:?}");
    assert!(is_crate(&px, point(&h, near)));
    for look in [Look::Wireframe, Look::Colliders] {
        edges(&mut h, look);
        assert!(picture(&h).0 == px, "{look:?}: another picture");
    }
    edges(&mut h, Look::Shaded);
    h.state_mut().animate = true;
    h.run_steps(16);
    assert!(alive(&h) > 5);
    let burning = changed(&px, &picture(&h).0, small.0).expect("it burns there too");
    let i = point(&h, [-1.2, 0.2, 0.5]) / 4;
    let fire = Pos2::new((i % small.0 as usize) as f32, (i / small.0 as usize) as f32);
    assert!(burning.expand(3.0).contains(fire), "{burning:?} {fire:?}");
    no_errors(&h);
    leave_temp_project(&repo);
}

/// The effects go by the switches, the quality and the scene: none without
/// the animations, fewer on a low preset, and what the last scene had in the
/// air is not in the next. One the project has not says so.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_effects_go_by_the_switches_and_the_scene() {
    use trino_core::QualityPreset;
    let with = |name: &str, x: f32, effect: &str, playing| {
        let mut e = Entity::new(name).at([x, 0.0, 0.0]);
        e.particles = Some(ParticlesComponent {
            playing,
            ..ParticlesComponent::new(effect)
        });
        e
    };
    let fire = with("fire", 0.0, "particles/campfire", true);
    let lost = with("lost", 2.0, "particles/none", true);
    let Some((mut h, tmp, repo)) = editor(vec![fire, lost], WIDE) else {
        return;
    };
    let mut next = trino_scene::Scene::new("next");
    next.entities = vec![with("waits", 0.0, "particles/campfire", false)];
    std::fs::write(tmp.path().join("scenes/next.scene.ron"), next.to_ron()).unwrap();
    h.run_steps(16);
    assert!(alive(&h) > 10);
    // Without the animations none plays, whatever the effects' own switch.
    h.state_mut().animate = false;
    h.run_steps(3);
    assert!(h.state().effects);
    assert_eq!(alive(&h), 0);
    let drawn = h.state().scene_view.stats.renders;
    h.run_steps(5);
    assert_eq!(h.state().scene_view.stats.renders, drawn);
    // (One left on its own: the button turns both on.)
    click(&mut h, "Play effects");
    assert!(h.state().animate && h.state().effects);
    // The toolbar's button shows them off while the animations are.
    let on = |h: &Harness<'static, App>| {
        use egui_kittest::kittest::NodeT as _;
        let button = h.get_by_label("Play effects");
        button.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    };
    assert!(on(&h));
    h.state_mut().animate = false;
    h.run_steps(2);
    assert!(!on(&h));
    h.state_mut().animate = true;
    h.run_steps(16);

    select(&mut h, &["lost"]);
    h.get_by_label_contains("The project has no effect `particles/none`");
    select(&mut h, &["fire"]);
    assert!(
        h.query_by_label_contains("The project has no effect")
            .is_none()
    );

    // A slow one is played on between two births, with nothing in the air.
    let fast = h.state().particles.clone();
    let fire = h.state_mut().particles.get_mut("campfire").unwrap();
    (fire.rate, fire.life) = (0.7, (0.05, 0.05));
    wait_for(&mut h, "the glow to end", |app| !app.scene_view.flashing());
    let drawn = h.state().scene_view.stats.renders;
    let between = (0..20).filter(|_| {
        h.run_steps(1);
        alive(&h) == 0
    });
    assert!(between.count() > 5);
    assert_eq!(h.state().scene_view.stats.renders, drawn + 20);
    *h.state_mut().particles = fast;
    h.run_steps(16);

    // The next scene's waits: at once there is nothing in the air.
    assert!(alive(&h) > 10);
    cmd(&mut h, Cmd::OpenScene("scenes/next.scene.ron".into()));
    assert_eq!(h.state().doc.scene.name, "next");
    assert_eq!(alive(&h), 0);
    cmd(&mut h, Cmd::SwitchScene(0));

    // A preset's share of the particles, on the machines that have presets.
    cmd(&mut h, Cmd::FocusTab(Tab::Game));
    let app = h.state_mut();
    app.game_view
        .set_profile_tier(SimProfile::Native, HwTier::Base, &app.project);
    let most = |h: &mut Harness<'static, App>, preset| {
        h.state_mut().game_view.quality = preset;
        h.run_steps(40);
        let step = |_| {
            h.run_steps(1);
            h.state().game_view.particles_alive()
        };
        (0..12).map(step).max().unwrap()
    };
    let high = most(&mut h, QualityPreset::High);
    let low = most(&mut h, QualityPreset::Low);
    // `campfire.particles.ron`: at most 40, and about 27 live at a time.
    let share = trino_core::QualitySettings::preset(QualityPreset::Low).particle_scale;
    let cap = (40.0 * share) as usize;
    assert!(
        (1..=cap).contains(&low) && high > cap,
        "{low} and {high}, {cap}"
    );
    no_errors(&h);
    leave_temp_project(&repo);
}

/// Play here has them as the views do: where the entity is, one that waits
/// not, over the scene and under its text; Stop leaves none.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_here_has_the_effects() {
    let mut fire = Entity::new("fire").at([0.0, 0.0, 0.0]);
    fire.particles = Some(ParticlesComponent::new("particles/campfire"));
    let Some((mut h, _tmp, repo)) = editor(vec![fire], WIDE) else {
        return;
    };
    let camera = &mut h.state_mut().doc.scene.environment_mut().camera;
    (camera.eye, camera.target) = ([0.0, 1.5, -5.0], [0.0, 0.5, 0.0]);
    h.run_steps(2);
    // (The preview is held back: a game has its effects all the same.)
    let app = h.state_mut();
    app.effects = false;
    // On a preset with half the particles: `campfire.particles.ron` has at
    // most 40, and about 27 live at a time.
    app.game_view
        .set_profile_tier(SimProfile::Native, HwTier::Base, &app.project);
    app.game_view.quality = trino_core::QualityPreset::Low;
    h.run_steps(4);
    cmd(&mut h, Cmd::PlayHere);
    let alive = |h: &Harness<'static, App>| h.state().game_view.play.as_ref().unwrap().particles();
    // (It runs by the clock.)
    wait_for(&mut h, "the fire", |app| {
        app.game_view.play.as_ref().unwrap().particles() == 20
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(30));
        h.run_steps(1);
        assert!(alive(&h) <= 20, "{}", alive(&h));
    }
    evidence(&mut h, "effect-in-play-here.png");
    // Red where the fire is, and not once its entity is out of sight.
    let game = &h.state().game_view;
    let (w, tall) = game.internal_size();
    let camera = game.play.as_ref().unwrap().game.camera();
    let whole = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, tall as f32));
    let proj = crate::gizmo::Proj::new(&camera, (w, tall), whole);
    let foot = proj.project(Vec3::new(0.0, 0.1, 0.0)).unwrap();
    let at = (foot.y as usize * w as usize + foot.x as usize) * 4;
    let red = |h: &Harness<'static, App>| is_crate(&h.state().game_view.pixels(), at);
    assert!(red(&h), "{foot:?}");
    h.state_mut().game_view.play.as_mut().unwrap().hide_all();
    wait_for(&mut h, "the last particle", |app| {
        app.game_view.play.as_ref().unwrap().particles() == 0
    });
    assert!(!red(&h), "{foot:?}");
    cmd(&mut h, Cmd::StopPlayHere);
    assert!(h.state().game_view.play.is_none());
    no_errors(&h);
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
    let mut waits = Entity::new("waits").at([-2.0, 0.0, 0.0]);
    waits.particles = Some(ParticlesComponent {
        playing: false,
        ..ParticlesComponent::new("particles/campfire")
    });
    let all = vec![
        crate_at("near", [0.0, 0.0, 0.0]),
        crate_at("far", [3.0, 0.4, 8.0]),
        camera,
        waits,
    ];
    let Some((mut h, _tmp, repo)) = editor(all, WIDE) else {
        return;
    };
    let picture = |h: &Harness<'static, App>| h.state().scene_view.camera_picture();
    assert!(picture(&h).is_none(), "nothing is selected");
    let alone = h.state().scene_view.pixels();
    select(&mut h, &["near"]);
    assert!(picture(&h).is_none(), "it is no camera");
    // Each has a pin of its kind, and only the selected one its lines.
    assert!(pinned(&h, "camera", icon::VIDEO_CAMERA));
    assert!(pinned(&h, "waits", icon::SPARKLE));
    assert_eq!(camera_edges(&h), 0);

    select(&mut h, &["camera"]);
    h.run_steps(3);
    // (Four edges, the frame at `far` and the mark over it.)
    assert_eq!(camera_edges(&h), 4 + 4 + 3);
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
    let size = (w as u32, (small.len() / 4 / w) as u32);
    let at = |h: &Harness<'static, App>, p: Vec3| seen_at(h, "camera", size, p);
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
    press_at(&mut h, place.center(), 1);
    assert_eq!(h.state().doc.sel.active().cloned(), Some(path.clone()));
    press_at(&mut h, place.right_top() + Vec2::new(-18.0, 12.0), 1);
    assert_eq!(through(&h), Some(path));
    assert!(picture(&h).is_none(), "the view is its picture");
    no_errors(&h);
    leave_temp_project(&repo);
}
