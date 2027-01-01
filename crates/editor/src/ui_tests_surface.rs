//! What a surface is made of, in the editor (issue #362): the debug views of
//! the Scene and Game views with the value under the pointer, and a material's
//! preview at its real size. Held to the scene's own numbers and to the
//! pictures' pixels.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use trino_core::{DebugProbe, DebugView, Vec3};
use trino_platform_pc::SimProfile;

use crate::app::{App, AssetSel, Cmd, Tab};
use crate::large_project;
use crate::material_preview::Shape;
use crate::ui_tests::{click, evidence, leave_temp_project, pick};
use crate::ui_tests_shell::scene_proj;

/// The editor on a box of 2 m seen from 6 m ahead, in a wall of bricks.
fn project() -> Option<(Harness<'static, App>, tempfile::TempDir)> {
    let dir = large_project::temp_dir();
    let write = |file: &str, text: &str| {
        let file = dir.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write(
        "assets/manifest.toml",
        "version = 1\n\n[sprites.bricks]\nfile = \"sprites/bricks.png\"\n\n\
         [models.crate]\nfile = \"models/crate.prim.ron\"\ntexture = \"sprites/bricks\"\n",
    );
    write(
        "assets/shared/models/crate.prim.ron",
        "(shape: Box(size: (2.0, 2.0, 2.0)), color: (255, 255, 255, 255))",
    );
    write(
        "assets/materials/bricks.material.ron",
        "(version: 1, texture: Some(\"sprites/bricks\"), gloss: 51)",
    );
    write("assets/materials/plain.material.ron", "(version: 1)");
    write(
        "scenes/main.scene.ron",
        "(version: 7, name: \"main\", environment: (
            clear: (10, 90, 40),
            camera: (eye: (0.0, 0.0, -6.0), target: (0.0, 0.0, 0.0), fov: 50.0),
         ), entities: [(name: \"box\", model: Some((
            path: \"models/crate\", material: Some(\"materials/bricks\"))))])",
    );
    let sprites = dir.path().join("assets/shared/sprites");
    std::fs::create_dir_all(&sprites).unwrap();
    let bricks = "assets/shared/sprites/textures/tex_bricks.png";
    std::fs::copy(
        large_project::repo().join(bricks),
        sprites.join("bricks.png"),
    )
    .unwrap();
    let mut h = large_project::open(dir.path(), Some("scenes/main.scene.ron"))?;
    let cam = &mut h.state_mut().scene_view.cam;
    cam.look_from(Vec3::new(0.0, 0.0, -6.0), Vec3::ZERO);
    h.run_steps(60);
    Some((h, dir))
}

/// The Scene view's submenu (the Game view's begins the same way).
const SURFACE_VIEW: &str = "Surface view ⏵";

fn leave() {
    leave_temp_project(&large_project::repo());
}

/// The value the Scene view says is at its middle.
fn in_the_middle(h: &mut Harness<'static, App>) -> Option<DebugProbe> {
    let middle = scene_proj(h).rect.center();
    h.hover_at(middle);
    h.run_steps(3);
    h.state().scene_view.reading.value
}

/// Every surface view of the Scene view says what the scene has at the
/// pointer; the menu, the depth's range, a parallel projection, the wireframe;
/// a still view draws nothing again; the Game view's console looks have four.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_views_show_what_the_surfaces_are_made_of() {
    let Some((mut h, _dir)) = project() else {
        return;
    };
    let lit = h.state().scene_view.pixels();
    click(&mut h, "View");
    click(&mut h, SURFACE_VIEW);
    click(&mut h, DebugView::Normals.label());
    h.run_steps(4);
    assert_eq!(h.state().scene_view.surface.view, DebugView::Normals);
    assert_eq!(h.state().scene_view.surface_drawn, DebugView::Normals);
    assert_ne!(h.state().scene_view.pixels(), lit, "another picture");
    match in_the_middle(&mut h) {
        Some(DebugProbe::Normal(n)) => {
            let off = [n[0], n[1], n[2] + 1.0].map(f32::abs);
            assert!(off.iter().all(|v| *v < 0.01), "{n:?}");
        }
        v => panic!("{v:?}"),
    }
    assert!(
        h.query_by_label_contains("-1.00").is_some(),
        "the legend says it"
    );
    evidence(&mut h, "surface_normals.png");
    // Over the line of the view's numbers, which stays in sight.
    let legend = h.get_by_label("+X").rect();
    let view = scene_proj(&h).rect;
    assert!(view.max.y - legend.max.y > 26.0, "{legend:?} in {view:?}");

    // The depth, and its range from the same menu.
    h.state_mut().scene_view.surface.view = DebugView::Depth;
    h.run_steps(3);
    let Some(DebugProbe::Meters(m)) = in_the_middle(&mut h) else {
        panic!("{:?}", h.state().scene_view.reading.value);
    };
    assert!((m - 5.0).abs() < 0.01, "{m}");
    click(&mut h, "View");
    click(&mut h, SURFACE_VIEW);
    click(&mut h, "Depth range");
    click(&mut h, "0 to 5 m");
    h.run_steps(3);
    assert_eq!(h.state().scene_view.surface.range, (0.0, 5.0));
    let says = in_the_middle(&mut h).expect("the box").to_string();
    assert!(h.query_by_label_contains(&says).is_some(), "{says}");
    evidence(&mut h, "surface_depth.png");

    // A view that stands still draws nothing again, with the pointer on it.
    let drawn = h.state().scene_view.stats.renders;
    h.run_steps(10);
    assert_eq!(h.state().scene_view.stats.renders, drawn);

    // In a parallel projection the world is drawn small: still meters.
    h.state_mut().scene_view.cam.ortho = true;
    h.run_steps(10);
    let Some(DebugProbe::Meters(m)) = in_the_middle(&mut h) else {
        panic!("{:?}", h.state().scene_view.reading.value);
    };
    assert!((m - 5.0).abs() < 0.02, "{m}");
    h.state_mut().scene_view.cam.ortho = false;

    // The other views, each with its value; the editor's grid is in none.
    for (view, want) in [
        (DebugView::Gloss, DebugProbe::Scalar(0.2)),
        (DebugView::Metal, DebugProbe::Scalar(0.0)),
        (DebugView::Lod, DebugProbe::Lod(0)),
        (DebugView::Overdraw, DebugProbe::Count(1)),
    ] {
        h.state_mut().scene_view.surface.view = view;
        h.run_steps(10);
        let got = in_the_middle(&mut h);
        let close = match (got, want) {
            (Some(DebugProbe::Scalar(a)), DebugProbe::Scalar(b)) => (a - b).abs() < 0.01,
            (got, want) => got == Some(want),
        };
        assert!(close, "{view:?}: {got:?}, not {want:?}");
        evidence(&mut h, &format!("surface_{}.png", view.key()));
    }

    // The wireframe look draws no surface: no view, until one is picked.
    h.state_mut().scene_view.tools.look = crate::tools::Look::Wireframe;
    h.run_steps(4);
    assert_eq!(h.state().scene_view.surface_drawn, DebugView::Off);
    click(&mut h, "View");
    click(&mut h, SURFACE_VIEW);
    click(&mut h, DebugView::Off.label());
    h.run_steps(4);
    assert_eq!(h.state().scene_view.tools.look, crate::tools::Look::Shaded);
    assert_eq!(h.state().scene_view.pixels(), lit, "the picture of before");

    // The Game view: a view the PC has and a console does not.
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(4);
    for (profile, view, drawn) in [
        (SimProfile::Native, DebugView::Normals, DebugView::Normals),
        (SimProfile::N64, DebugView::Normals, DebugView::Off),
        (SimProfile::N64, DebugView::Wire, DebugView::Wire),
        (SimProfile::N3ds, DebugView::Masks, DebugView::Masks),
    ] {
        let app = h.state_mut();
        let tier = trino_core::HwTier::Base;
        app.game_view.set_profile_tier(profile, tier, &app.project);
        app.game_view.surface.view = view;
        h.run_steps(4);
        assert_eq!(
            h.state().game_view.surface_drawn,
            drawn,
            "{profile:?} {view:?}"
        );
        let says = h.query_by_label_contains("not in this look").is_some();
        assert_eq!(says, drawn != view, "{profile:?} {view:?}");
        evidence(
            &mut h,
            &format!("surface_game_{profile:?}_{}.png", view.key()),
        );
    }
    leave();
}

fn preview(h: &Harness<'static, App>) -> Vec<u8> {
    let p = h.state().material_preview.preview.as_ref();
    p.expect("drawn").renderer.read_offscreen()
}

fn differ(a: &[u8], b: &[u8]) -> usize {
    let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
    pixels.filter(|(a, b)| a != b).count() + a.len().abs_diff(b.len()) / 4
}

/// A textured material on the four shapes, at two sizes of its texture, under
/// both lights, in the consoles' looks, beside the figure and the rule, turned
/// with the mouse, and in a window of its own.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_material_is_previewed_at_its_real_size() {
    let Some((mut h, _dir)) = project() else {
        return;
    };
    let select = |h: &mut Harness<'static, App>, name: &str| {
        let material = AssetSel::Material(format!("materials/{name}"));
        h.state_mut().cmds.push(Cmd::SelectAsset(material));
        h.run_steps(20);
    };
    select(&mut h, "bricks");
    h.state_mut().material_preview.scale = false;
    let mut pictures: Vec<Vec<u8>> = Vec::new();
    for shape in Shape::ALL {
        click(&mut h, shape.label());
        h.run_steps(3);
        assert_eq!(h.state().material_preview.shape, shape);
        let picture = preview(&h);
        evidence(&mut h, &format!("material_{}.png", shape.label()));
        // The bricks' own 40 colors, where the background has one.
        let mut colors: Vec<_> = picture.as_chunks::<4>().0.to_vec();
        colors.sort_unstable();
        colors.dedup();
        assert!(colors.len() > 30, "{shape:?}: {} colors", colors.len());
        for before in &pictures {
            assert!(differ(before, &picture) > 1000, "{shape:?}");
        }
        pictures.push(picture);
    }
    // (The last is the corner.) Without the texture, another picture.
    let corner = pictures.pop().unwrap();
    select(&mut h, "plain");
    assert!(differ(&corner, &preview(&h)) > 1000);
    select(&mut h, "bricks");
    assert_eq!(differ(&corner, &preview(&h)), 0, "the same picture again");

    // A repeat to half a meter: more bricks.
    pick(&mut h, "Texture repeat", "0.5 m");
    assert_eq!(h.state().material_preview.repeat, 0.5);
    assert!(differ(&corner, &preview(&h)) > 1000);
    h.state_mut().material_preview.repeat = 1.0;
    h.run_steps(3);

    click(&mut h, "Figure and rule");
    h.run_steps(3);
    assert!(differ(&corner, &preview(&h)) > 200, "they stand beside it");
    click(&mut h, "Scene light");
    h.run_steps(3);
    let picture = preview(&h);
    assert_eq!(picture[..3], [10, 90, 40], "the scene's background");
    evidence(&mut h, "material_scene_light.png");

    for (profile, name, size) in [
        (SimProfile::N64, "N64 look", 320 * 240 * 4),
        (SimProfile::N3ds, "3DS look", 400 * 240 * 4),
        (SimProfile::Native, "PC look", picture.len()),
    ] {
        click(&mut h, name);
        h.run_steps(4);
        assert_eq!(h.state().material_preview.profile, profile);
        assert_eq!(preview(&h).len(), size, "{name}");
        evidence(&mut h, &format!("material_{profile:?}.png"));
    }

    // Turned with the mouse: egui's drag, over the picture.
    let before = preview(&h);
    let at = h.state().material_preview.place.expect("laid out").center();
    h.hover_at(at);
    h.run_steps(1);
    h.drag_at(at);
    h.run_steps(1);
    h.hover_at(at + egui::vec2(60.0, 0.0));
    h.run_steps(2);
    h.drop_at(at + egui::vec2(60.0, 0.0));
    h.run_steps(10);
    assert!(differ(&before, &preview(&h)) > 1000);

    // Its gloss as the surface view says it.
    h.state_mut().material_preview.surface.view = DebugView::Gloss;
    h.run_steps(3);
    h.hover_at(at);
    h.run_steps(3);
    assert!(h.query_by_label_contains("0.20").is_some());
    h.state_mut().material_preview.surface.view = DebugView::Off;

    // In a window, larger; closed, it is back in the Inspector.
    let small = preview(&h).len();
    click(&mut h, "In a window of its own");
    h.run_steps(5);
    assert!(h.state().material_preview.window);
    assert!(preview(&h).len() > small, "larger");
    evidence(&mut h, "material_window.png");
    click(&mut h, "Back to the Inspector");
    h.run_steps(5);
    assert!(!h.state().material_preview.window);
    assert_eq!(preview(&h).len(), small);
    leave();
}
