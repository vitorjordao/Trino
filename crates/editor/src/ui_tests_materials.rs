//! Materials and the asset browser (issue #336): a material dragged from
//! Assets onto a surface in the Scene view, a slot of the Inspector and a
//! row of the Hierarchy; one material per submesh; the folder tree. What a
//! view takes a material on is held to its picture, pixel by pixel.
//!
//! Like the other UI tests here: `--ignored --test-threads=1`.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use trino_core::Vec3;
use trino_scene::{Entity, MaterialDef, ModelComponent, Prefab, PrefabInstance};

use crate::app::{App, Cmd, Tab};
use crate::panels::assets::AssetTab;
use crate::ui_tests::{
    assets_label, click, evidence, find, leave_temp_project, pick, press, temp_project_app_timed,
    temp_project_app_with, wait_for,
};
use crate::ui_tests_shell::scene_proj;

/// A model of two quads, each a submesh with its own material, and its entry
/// in the manifest. A quad faces where its corners go around
/// counter-clockwise.
fn write_quads(project: &std::path::Path, name: &str, quads: [(&str, [[f32; 3]; 4]); 2]) {
    let mut bin: Vec<u8> = Vec::new();
    let mut put = |v: Vec3| {
        [v.x, v.y, v.z]
            .iter()
            .for_each(|v| bin.extend(v.to_le_bytes()))
    };
    let corners = quads.map(|(_, q)| q.map(|[x, y, z]| Vec3::new(x, y, z)));
    corners.iter().flatten().for_each(|p| put(*p));
    for [a, b, c, _] in corners {
        let up = (b - a).cross(c - a).normalized();
        (0..4).for_each(|_| put(up));
    }
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend(i.to_le_bytes());
    }
    let dir = project.join("assets/shared/models");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.bin")), &bin).unwrap();
    let bounds = |q: [Vec3; 4], f: fn(f32, f32) -> f32| {
        let v = q.into_iter().reduce(|a, b| {
            let (x, y, z) = (f(a.x, b.x), f(a.y, b.y), f(a.z, b.z));
            Vec3::new(x, y, z)
        });
        let v = v.unwrap();
        format!("[{:?}, {:?}, {:?}]", v.x, v.y, v.z)
    };
    let positions = [0, 1].map(|i| {
        let (min, max) = (bounds(corners[i], f32::min), bounds(corners[i], f32::max));
        format!(
            r#"{{"bufferView": {i}, "componentType": 5126, "count": 4, "type": "VEC3", "min": {min}, "max": {max}}}"#
        )
    });
    let gltf = format!(
        r#"{{"asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [0]}}],
"nodes": [{{"mesh": 0}}],
"materials": [{{"name": "{}"}}, {{"name": "{}"}}],
"meshes": [{{"primitives": [
  {{"attributes": {{"POSITION": 0, "NORMAL": 2}}, "indices": 4, "material": 0}},
  {{"attributes": {{"POSITION": 1, "NORMAL": 3}}, "indices": 4, "material": 1}}]}}],
"buffers": [{{"uri": "{name}.bin", "byteLength": {}}}],
"bufferViews": [
  {{"buffer": 0, "byteOffset": 0, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 48, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 96, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 144, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 192, "byteLength": 12}}],
"accessors": [
  {}, {},
  {{"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC3"}},
  {{"bufferView": 3, "componentType": 5126, "count": 4, "type": "VEC3"}},
  {{"bufferView": 4, "componentType": 5123, "count": 6, "type": "SCALAR"}}]}}"#,
        quads[0].0,
        quads[1].0,
        bin.len(),
        positions[0],
        positions[1],
    );
    std::fs::write(dir.join(format!("{name}.gltf")), gltf).unwrap();
    let manifest = project.join("assets/manifest.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str(&format!(
        "\n[models.{name}]\nfile = \"models/{name}.gltf\"\nsubmeshes = true\n"
    ));
    std::fs::write(&manifest, text).unwrap();
}

/// `slab`, 4 x 2 m facing up in two halves, `left` (x < 0) and `right`;
/// `sheet`, 2 x 2 m with two sides, `top` and `bottom`.
fn write_models(project: &std::path::Path) {
    let up = |a: f32, b: f32| [[a, 0.0, -1.0], [a, 0.0, 1.0], [b, 0.0, 1.0], [b, 0.0, -1.0]];
    let halves = [("left", up(-2.0, 0.0)), ("right", up(0.0, 2.0))];
    write_quads(project, "slab", halves);
    let mut down = up(-1.0, 1.0);
    down.reverse();
    write_quads(project, "sheet", [("top", up(-1.0, 1.0)), ("bottom", down)]);
}

/// The editor on a project with the slab high above everything, seen from
/// above: as an entity, and as the part `Bench/seat` of the prefab `bench`.
fn slab_app() -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    slab_app_with(&["props/metal/rust", "props/bark", "walls/brick"])
}

/// [`slab_app`] with these materials next to the engine's.
fn slab_app_with(
    materials: &[&str],
) -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, p| {
        write_models(p);
        for name in materials {
            let file = p.join(format!("assets/materials/{name}.material.ron"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, MaterialDef::default().to_ron()).unwrap();
        }
    })?;
    let slab = |name: &str, x: f32| {
        let mut e = Entity::new(name).with_model(ModelComponent::new("models/slab"));
        e.transform.pos = [x, 0.0, 0.0];
        e
    };
    let app = h.state_mut();
    let mut root = Entity::new("Bench");
    root.children.push(slab("seat", 0.0));
    app.lib
        .prefabs
        .insert("prefabs/bench".into(), Prefab::new(root));
    let mut lone = slab("slab", 0.0);
    lone.transform.pos = [0.0, 60.0, 0.0];
    let mut bench = Entity::new("bench");
    bench.prefab = Some(PrefabInstance::new("prefabs/bench"));
    bench.transform.pos = [0.0, 60.0, 3.0];
    app.doc.scene.entities.extend([lone, bench]);
    app.cmds.push(Cmd::FocusTab(Tab::Assets));
    app.assets_tab = AssetTab::Materials;
    app.scene_view
        .cam
        .look_from(Vec3::new(0.0, 67.0, -2.0), Vec3::new(0.0, 60.0, 1.0));
    h.run_steps(8);
    Some((h, tmp, repo))
}

/// Drag the Assets tile named `tile` to `to`, with `held` down at the drop.
pub(crate) fn drag_tile(
    h: &mut Harness<'static, App>,
    tile: &str,
    to: egui::Pos2,
    held: egui::Modifiers,
) {
    carry_tile(h, tile, to, held);
    drop_tile(h, to, held);
}

/// [`drag_tile`] up to the drop. (The tile is searched for first: the grid
/// scrolls.)
fn carry_tile(h: &mut Harness<'static, App>, tile: &str, to: egui::Pos2, held: egui::Modifiers) {
    h.state_mut().assets_filter = tile.into();
    h.run_steps(3);
    let from = assets_label(h, tile).center() + egui::vec2(0.0, -40.0);
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
    h.event_modifiers(egui::Event::PointerMoved(to), held);
    h.run_steps(1);
    evidence(h, &format!("drag-{tile}.png"));
}

fn drop_tile(h: &mut Harness<'static, App>, to: egui::Pos2, held: egui::Modifiers) {
    h.event_modifiers(
        egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: held,
        },
        held,
    );
    h.run_steps(4);
}

/// The color the Scene view drew under `at`.
fn shown(h: &Harness<'static, App>, at: egui::Pos2) -> (u8, u8, u8) {
    let view = &h.state().scene_view;
    let (w, _) = view.internal_size();
    let p = at - scene_proj(h).rect.min;
    let i = (p.y as usize * w as usize + p.x as usize) * 4;
    let px = view.pixels();
    (px[i], px[i + 1], px[i + 2])
}

fn model(h: &Harness<'static, App>, name: &str) -> ModelComponent {
    let scene = &h.state().doc.scene;
    scene
        .get(&find(scene, name))
        .unwrap()
        .model
        .clone()
        .unwrap()
}

/// Where a point of the world is on screen.
fn on_screen(h: &Harness<'static, App>, x: f32, y: f32, z: f32) -> egui::Pos2 {
    scene_proj(h).project(Vec3::new(x, y, z)).expect("in view")
}

/// A material dropped in the Scene view goes on the submesh under the
/// pointer, with Alt on the whole model, and on a prefab's part as this
/// instance's own; each drop is one step to undo.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_material_dropped_on_a_surface_goes_on_it() {
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let none = egui::Modifiers::NONE;
    let names = &h.state().project.models["models/slab"].submeshes;
    assert_eq!(names, &["left", "right"]);
    let before = h.state().doc.scene.clone();

    let left = on_screen(&h, -1.0, 60.0, 0.0);
    let right = on_screen(&h, 1.0, 60.0, 0.0);
    drag_tile(&mut h, "autumn", right, none);
    assert_eq!(model(&h, "slab").materials, ["", "materials/autumn"]);
    assert_eq!(model(&h, "slab").material, None);
    // The view draws it so: orange there, and the other half as it was.
    let (r, _, b) = shown(&h, right);
    assert!(r > b + 80, "{r} {b}");
    let (r, _, b) = shown(&h, left);
    assert!(r.abs_diff(b) < 40, "{r} {b}");
    let one = h.state().doc.scene.clone();
    drag_tile(&mut h, "stone", left, none);
    assert_eq!(
        model(&h, "slab").materials,
        ["materials/stone", "materials/autumn"]
    );
    evidence(&mut h, "materials-dropped.png");
    // What is drawn has it too.
    let item = h.state().resolved.items.iter().find(|i| i.name == "slab");
    assert_eq!(item.unwrap().surfaces.len(), 2);
    let said = |h: &Harness<'static, App>| {
        let mut all = h.state().resolved.warnings.clone();
        all.retain(|w| w.contains("materials"));
        all
    };
    assert_eq!(said(&h), [""; 0]);
    // Nor once the model was baked again: what the scene is checked with
    // follows it.
    let app = h.state_mut();
    app.lib.model_submeshes.clear();
    app.rebake("models/slab");
    assert_eq!(app.lib.model_submeshes.get("models/slab"), Some(&2));
    app.lib.model_submeshes.clear();
    let (tx, rx) = std::sync::mpsc::channel();
    app.asset_events = rx;
    let ids = vec![trino_core::asset_id("models/slab")];
    let files = Vec::new();
    tx.send(trino_asset_pipeline::watch::Changed { ids, files })
        .unwrap();
    h.run_steps(3);
    let known = &h.state().lib.model_submeshes;
    assert_eq!(known.get("models/slab"), Some(&2));
    assert_eq!(said(&h), [""; 0]);
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert_eq!(h.state().doc.scene, one, "one drop, one step");

    drag_tile(&mut h, "metal", left, egui::Modifiers::ALT);
    let whole = model(&h, "slab");
    assert_eq!(whole.material.as_deref(), Some("materials/metal"));
    assert!(whole.materials.is_empty(), "{:?}", whole.materials);

    // The bench is an instance: its part gets an override, the prefab keeps
    // what it had.
    let seat = on_screen(&h, 1.0, 60.0, 3.0);
    drag_tile(&mut h, "autumn", seat, none);
    let scene = &h.state().doc.scene;
    let bench = scene.get(&find(scene, "bench")).unwrap().prefab.clone();
    let own = bench.unwrap().overrides;
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].target, "seat");
    assert_eq!(own[0].material.as_deref(), Some("materials/autumn"));
    let (r, _, b) = shown(&h, seat);
    assert!(r > b + 80, "{r} {b}");

    // On nothing: nothing.
    let now = h.state().doc.scene.clone();
    let sky = on_screen(&h, 6.0, 60.0, 0.0);
    drag_tile(&mut h, "stone", sky, none);
    assert_eq!(h.state().doc.scene, now);
    // On a row of the Hierarchy: the model's, not a new child.
    h.state_mut().hierarchy_filter = "slab".into();
    h.run_steps(3);
    let row = h
        .query_all_by_label_contains("slab")
        .map(|n| n.rect())
        .find(|r| r.max.x < 400.0 && r.min.y > 140.0)
        .expect("the slab's row");
    drag_tile(&mut h, "stone", row.center(), none);
    let slab = h.state().doc.scene.get(&find(&now, "slab")).unwrap();
    let on = slab.model.as_ref().unwrap().material.as_deref();
    assert_eq!(on, Some("materials/stone"));
    assert!(slab.children.is_empty());
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert_eq!(h.state().doc.scene, now);
    assert_ne!(now, before);
    leave_temp_project(&repo);
}

/// The Inspector has a material for each submesh, by its name in the model,
/// picked from a list or dropped; a list written for another model says so
/// and one button puts it right.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_inspector_has_a_material_for_each_submesh() {
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let path = find(&h.state().doc.scene, "slab");
    h.state_mut().cmds.push(Cmd::Select(Some(path.clone())));
    h.run_steps(4);
    h.get_by_label("0 left");
    h.get_by_label("1 right");
    pick(&mut h, "Material of submesh 1", "materials/autumn");
    assert_eq!(model(&h, "slab").materials, ["", "materials/autumn"]);
    let slot = h.get_by_label("Material of submesh 0").rect().center();
    drag_tile(&mut h, "stone", slot, egui::Modifiers::NONE);
    assert_eq!(
        model(&h, "slab").materials,
        ["materials/stone", "materials/autumn"]
    );
    evidence(&mut h, "materials-slots.png");
    let all = h.get_by_label("Material of submesh 0").rect();
    let whole = h
        .query_all_by_role(egui::accesskit::Role::ComboBox)
        .map(|n| n.rect())
        .filter(|r| r.max.y <= all.min.y && (r.min.x - all.min.x).abs() < 2.0)
        .max_by(|a, b| a.min.y.total_cmp(&b.min.y))
        .expect("Material, above the slots");
    drag_tile(&mut h, "metal", whole.center(), egui::Modifiers::NONE);
    let m = model(&h, "slab");
    assert_eq!(m.material.as_deref(), Some("materials/metal"));
    assert_eq!(m.materials.len(), 2, "the slots keep theirs");
    // Both back to the model's: no list left.
    pick(&mut h, "Material of submesh 0", "Same as Material");
    pick(&mut h, "Material of submesh 1", "Same as Material");
    assert!(model(&h, "slab").materials.is_empty());

    // Three entries, for a model of two.
    let edit = |h: &mut Harness<'static, App>, f: &dyn Fn(&mut ModelComponent)| {
        f(h.state_mut()
            .doc
            .scene
            .get_mut(&path)
            .unwrap()
            .model
            .as_mut()
            .unwrap());
        h.run_steps(4);
    };
    let three = vec!["materials/autumn".to_string(); 3];
    edit(&mut h, &|m| m.materials = three.clone());
    evidence(&mut h, "materials-another-number.png");
    h.get_by_label_contains("3 materials: this model has another number");
    click(&mut h, "One for each");
    assert_eq!(model(&h, "slab").materials, three[..2]);
    // A model with one surface has no slots, and a list says so.
    edit(&mut h, &|m| m.path = "models/crate".into());
    assert!(h.query_by_label("Material of submesh 0").is_none());
    h.get_by_label_contains("2 materials: this model has one surface");
    click(&mut h, "Use Material alone");
    assert!(model(&h, "slab").materials.is_empty());
    leave_temp_project(&repo);
}

/// Assets shows the folders of the logical paths: one picked is all the grid
/// shows, a new material starts in it, and each tab has its own.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_asset_browser_follows_the_folders() {
    let Some((mut h, tmp, repo)) = slab_app() else {
        return;
    };
    let tiles = |h: &Harness<'static, App>, name: &str| {
        let groups = h.get_by_label_contains("Groups").rect();
        h.query_all_by_label(name)
            .any(|n| n.rect().min.y > groups.min.y && n.rect().min.x > groups.min.x)
    };
    assert!(tiles(&h, "props/bark") && tiles(&h, "autumn"));
    evidence(&mut h, "assets-folders.png");
    click(&mut h, "props 2");
    let folder = |h: &Harness<'static, App>, t: AssetTab| h.state().assets_folders.get(&t).cloned();
    assert_eq!(folder(&h, AssetTab::Materials).as_deref(), Some("props"));
    assert!(
        tiles(&h, "bark") && tiles(&h, "metal/rust"),
        "named from it"
    );
    assert!(!tiles(&h, "autumn") && !tiles(&h, "walls/brick"));
    // The search looks in the folder; the button beside its box stays there.
    let add = |h: &Harness<'static, App>| {
        let on_bar = |r: &egui::Rect| r.min.y > 760.0 && r.max.y < 860.0;
        let all = h.query_all_by_label(crate::theme::icon::PLUS);
        all.map(|n| n.rect()).find(on_bar).expect("the button")
    };
    let was = add(&h);
    h.state_mut().assets_filter = "b".into();
    h.run_steps(3);
    assert_eq!(add(&h), was);
    assert!(tiles(&h, "bark") && !tiles(&h, "metal/rust") && !tiles(&h, "walls/brick"));
    h.state_mut().assets_filter.clear();
    h.run_steps(2);
    click(&mut h, "metal 1");
    assert!(tiles(&h, "rust") && !tiles(&h, "bark"));

    // A new material starts in the folder, and its file does too.
    match crate::dialogs::Dialog::new_material("props/metal") {
        crate::dialogs::Dialog::NewMaterial { name, .. } => assert_eq!(name, "props/metal/"),
        _ => unreachable!(),
    }
    h.state_mut().cmds.push(Cmd::NewMaterial(
        "props/metal/gold".into(),
        Box::default(),
        None,
    ));
    h.run_steps(12);
    assert!(tiles(&h, "gold"));
    let file = "assets/materials/props/metal/gold.material.ron";
    assert!(tmp.path().join(file).is_file());

    // Another tab has its own folder; back here this one is still open.
    h.state_mut().assets_tab = AssetTab::Audio;
    h.run_steps(3);
    assert_eq!(folder(&h, AssetTab::Audio), None);
    h.get_by_label_contains("music ");
    h.state_mut().assets_tab = AssetTab::Materials;
    h.run_steps(3);
    assert!(tiles(&h, "rust") && !tiles(&h, "autumn"));
    h.query_all_by_label_contains("All folders")
        .next()
        .expect("the way back")
        .click();
    h.run_steps(3);
    assert!(tiles(&h, "autumn") && tiles(&h, "props/metal/rust"));
    // No folders, no tree.
    h.state_mut().assets_tab = AssetTab::Models;
    h.run_steps(3);
    assert!(h.query_by_label_contains("All folders").is_none());
    leave_temp_project(&repo);
}

/// Unlit materials of one color, whatever the model's own are.
fn add_colors(h: &mut Harness<'static, App>) {
    let materials = &mut h.state_mut().lib.materials;
    for (name, emissive, double_sided) in [
        ("red", [255, 0, 0], false),
        ("blue", [0, 0, 255], false),
        ("red-both", [255, 0, 0], true),
    ] {
        let def = MaterialDef {
            tint: [0, 0, 0, 255],
            emissive,
            double_sided,
            shading: trino_scene::ShadingDef::Unlit,
            ..MaterialDef::default()
        };
        materials.insert(format!("materials/{name}"), def);
    }
}

/// `path` at `pos` with a material for each submesh.
fn painted(name: &str, path: &str, pos: [f32; 3], materials: &[&str]) -> Entity {
    let mut m = ModelComponent::new(path);
    m.materials = materials.iter().map(|m| format!("materials/{m}")).collect();
    let mut e = Entity::new(name).with_model(m);
    e.transform.pos = pos;
    e
}

/// Where a material would land is where its surface shows: every few pixels
/// of the Scene view (or the Game view), what [`Viewport::surface_at`] finds
/// has the material whose color is in the picture there. Returns how many
/// pixels were red and how many blue.
fn takes_what_shows(h: &Harness<'static, App>, game: bool, case: &str) -> (usize, usize) {
    let app = h.state();
    let mut input = app.view_input();
    let (view, camera) = match game {
        true => {
            input.resolved = &app.resolved_game;
            let camera = app.doc.scene.environment.core_camera();
            (&app.game_view, camera)
        }
        false => (&app.scene_view, app.scene_view.cam.camera()),
    };
    let (w, tall) = view.internal_size();
    let pixels = view.pixels();
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, tall as f32));
    let proj = crate::gizmo::Proj::new(&camera, (w, tall), rect);
    let color = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        match (pixels[i] > 170, pixels[i + 2] > 170) {
            (true, false) => "red",
            (false, true) => "blue",
            _ => "",
        }
    };
    let (mut red, mut blue) = (0, 0);
    let step = (w / 110).max(3);
    for y in (2..tall - 2).step_by(step as usize) {
        for x in (2..w - 2).step_by(step as usize) {
            let shows = color(x, y);
            let around = (0..9).map(|k| color(x + k % 3 - 1, y + k / 3 - 1));
            if around.into_iter().any(|c| c != shows) {
                continue; // an edge: which side the pixel took is chance
            }
            let at = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
            let hit = view.surface_at(&proj, &input, at, false);
            let takes = hit.map_or(String::new(), |on| {
                let on = on.unwrap_or_else(|why| panic!("{case}, {x} {y}: {why}"));
                let model = app.doc.scene.get(&on.path).unwrap().model.clone().unwrap();
                let own = on.slot.and_then(|(i, _)| model.materials.get(i).cloned());
                own.or(model.material).unwrap()
            });
            let takes = takes.trim_start_matches("materials/");
            let takes = takes.trim_end_matches("-both");
            assert_eq!(takes, shows, "{case}, {x} {y}");
            red += (shows == "red") as usize;
            blue += (shows == "blue") as usize;
        }
    }
    println!("{case}: {red} red, {blue} blue");
    (red, blue)
}

/// Mirrored, seen from behind, half double-sided, with a list too short, at
/// a LOD level, posed: a material goes on what the Scene view shows.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_scene_view_takes_a_material_where_it_shows_one() {
    use trino_scene::{AnimComponent, AnimGraphComponent, LodDef};
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    add_colors(&mut h);
    h.state_mut().scene_view.show_grid = false;
    h.state_mut().doc.scene.environment = Default::default();
    // (The clips run for a hundred seconds already: at a speed of 0.005 a few
    // frames more change nothing.)
    let started = std::time::Duration::from_secs(100);
    h.state_mut().anim_start = std::time::Instant::now().checked_sub(started).unwrap();
    let above = (Vec3::new(0.0, 67.0, -2.0), Vec3::new(0.0, 60.0, 1.0));
    let below = (Vec3::new(0.0, 53.0, -2.0), Vec3::new(0.0, 60.0, 1.0));
    let near = (Vec3::new(2.2, 61.6, -2.4), Vec3::new(0.0, 60.9, 0.0));
    let mut look = |case: &str, (eye, at): (Vec3, Vec3), entities: Vec<Entity>| {
        let app = h.state_mut();
        app.doc.scene.entities = entities;
        app.scene_view.cam.look_from(eye, at);
        h.run_steps(12);
        let seen = takes_what_shows(&h, false, case);
        evidence(&mut h, &format!("shows-{}.png", case.replace(' ', "-")));
        seen
    };
    let at = [0.0, 60.0, 0.0];
    let slab = |materials: &[&str]| painted("slab", "models/slab", at, materials);
    let sheet = || painted("sheet", "models/sheet", at, &["red", "blue"]);
    let mirrored = |mut e: Entity| {
        e.transform.scale = [-1.0, 1.0, 1.0];
        e
    };
    let both = |seen: (usize, usize)| seen.0 > 50 && seen.1 > 50;
    let red = |seen: (usize, usize)| seen.0 > 50 && seen.1 == 0;
    let blue = |seen: (usize, usize)| seen.0 == 0 && seen.1 > 50;

    let halves = || slab(&["red", "blue"]);
    assert!(both(look("slab", above, vec![halves()])));
    assert_eq!(look("slab from behind", below, vec![halves()]), (0, 0));
    assert!(both(look("mirrored slab", above, vec![mirrored(halves())])));
    let behind = look("mirrored slab from behind", below, vec![mirrored(halves())]);
    assert_eq!(behind, (0, 0));
    assert!(red(look("mirrored sheet", above, vec![mirrored(sheet())])));
    let under = look("mirrored sheet from below", below, vec![mirrored(sheet())]);
    assert!(blue(under));
    let mut turned = mirrored(halves());
    turned.transform.set_rot([25.0, 40.0, -15.0]);
    turned.transform.scale = [1.4, 1.0, -0.6];
    assert!(both(look("turned and mirrored", above, vec![turned])));
    let half = look("one side of two", below, vec![slab(&["red-both", "blue"])]);
    assert!(red(half), "{half:?}");
    assert!(red(look("a short list", above, vec![slab(&["red"])])));

    // Culled from here, and over the one that shows; then a lighter model.
    let far = |path: Option<&str>| LodDef {
        distance: 2.0,
        path: path.map(String::from),
        impostor: None,
        platforms: Default::default(),
    };
    let mut over = painted("over", "models/slab", [0.0, 61.0, 0.0], &["red", "red"]);
    over.model.as_mut().unwrap().lod = vec![far(None)].into();
    let under = || slab(&["blue", "blue"]);
    assert!(blue(look("culled", above, vec![over.clone(), under()])));
    let m = over.model.as_mut().unwrap();
    m.lod = vec![far(Some("models/sheet"))].into();
    m.materials.clear();
    m.material = Some("materials/red".into());
    let lighter = look("a lighter model", above, vec![over.clone(), under()]);
    assert!(both(lighter), "{lighter:?}");

    // Posed: the clip's first frame, which is not how the model rests, and
    // a graph playing.
    let walker = |path: &str, clip: Option<&str>| {
        let mut e = painted("walker", path, at, &[]);
        let m = e.model.as_mut().unwrap();
        m.material = Some("materials/red".into());
        m.anim = clip.map(|clip| AnimComponent {
            clip: clip.into(),
            speed: 0.0,
        });
        e
    };
    for (path, clip) in [("models/strider", "run"), ("models/robot", "walk")] {
        let seen = look(clip, near, vec![walker(path, Some(clip))]);
        assert!(red(seen), "{path}: {seen:?}");
    }
    let mut graph = walker("models/strider", None);
    graph.anim_graph = Some(AnimGraphComponent {
        graph: "anim/strider".into(),
        state: None,
        params: Default::default(),
        root_motion: false,
    });
    assert!(red(look("a graph", near, vec![graph])));
    // One in front of another, in three poses, stretched and mirrored: each
    // is found by a bound of its own, and the nearest first, whatever their
    // order in the scene. The hop is held in the air, well out of where the
    // model rests. (Apart enough not to go through each other: where two do,
    // either may show.)
    let posed = |i: usize, pos: [f32; 3], scale: [f32; 3]| {
        let mut e = walker("models/strider", Some(["run", "idle", "hop"][i % 3]));
        let m = e.model.as_mut().unwrap();
        m.material = Some(["materials/red", "materials/blue"][i % 2].into());
        if i % 3 == 2 {
            m.anim.as_mut().unwrap().speed = 0.5 / 100.0;
        }
        e.transform.pos = pos;
        e.transform.scale = scale;
        e
    };
    let crowd = (0..12).map(|k| {
        let i = k * 5 % 12;
        let (row, col) = (i / 4, i % 4);
        let scale = [[1.0; 3], [0.5, 1.7, 1.0], [-1.0, 1.0, 1.3]][(row + i) % 3];
        posed(i, [col as f32 * 1.3 - 2.0, 60.0, row as f32 * 1.8], scale)
    });
    let crowd = crowd.collect();
    let seen = look("a crowd", near, crowd);
    assert!(both(seen), "{seen:?}");
    leave_temp_project(&repo);
}

/// A hover is every frame: only the few models whose bound the ray enters
/// have their vertices gone through, in a crowd that walks too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_hover_goes_through_the_few_models_it_meets() {
    use trino_scene::AnimComponent;
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let walker = |name: String, pos: [f32; 3]| {
        let mut e = painted(&name, "models/robot", pos, &[]);
        e.model.as_mut().unwrap().anim = Some(AnimComponent {
            clip: "walk".into(),
            speed: 1.0,
        });
        e
    };
    // The models gone through, and what is hit, at each of `n` x `n` points.
    let mut hover = |entities: Vec<Entity>, (eye, at): (Vec3, Vec3), n: u32| {
        let app = h.state_mut();
        app.doc.scene.entities = entities;
        app.scene_view.cam.look_from(eye, at);
        h.run_steps(12);
        let app = h.state();
        let (input, view) = (app.view_input(), &app.scene_view);
        assert!(input.animate);
        let (w, tall) = view.internal_size();
        let size = egui::vec2(w as f32, tall as f32);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let proj = crate::gizmo::Proj::new(&view.cam.camera(), (w, tall), rect);
        let points = (0..n * n).map(|i| egui::vec2((i % n) as f32 + 0.5, (i / n) as f32 + 0.5));
        let each = points.map(|p| {
            crate::dress::WALKED.set(0);
            let at = (p / n as f32 * size).to_pos2();
            let hit = view.surface_at(&proj, &input, at, false);
            let path = hit.map(|on| on.expect("a robot takes one").path);
            (crate::dress::WALKED.get(), path)
        });
        each.collect::<Vec<_>>()
    };
    let field = (0..400).map(|i| {
        let pos = [(i % 20) as f32 * 2.5, 60.0, (i / 20) as f32 * 2.5];
        walker(format!("robot-{i}"), pos)
    });
    let eye = (Vec3::new(24.0, 90.0, -14.0), Vec3::new(24.0, 60.0, 22.0));
    let seen = hover(field.collect(), eye, 40);
    let hit: std::collections::BTreeSet<_> = seen.iter().filter_map(|s| s.1.clone()).collect();
    assert!(hit.len() > 60, "{} of them hit", hit.len());
    let most = seen.iter().map(|s| s.0).max().unwrap();
    assert!(most <= 6, "{most} of 400 at one point");

    // One behind another, the last one first in the scene: the first is hit,
    // and those behind it are left.
    let file = (0..60)
        .rev()
        .map(|i| walker(format!("robot-{i}"), [0.0, 60.0, i as f32 * 3.0]));
    let eye = (Vec3::new(0.0, 60.8, -6.0), Vec3::new(0.0, 60.8, 0.0));
    let seen = hover(file.collect(), eye, 1);
    assert_eq!(seen, [(1, Some(vec![59]))]);
    leave_temp_project(&repo);
}

/// The Game view shows less than the Scene view, and a console's profile
/// draws the inside of a mirrored model, as the console does.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_game_view_takes_a_material_where_it_shows_one() {
    use trino_platform_pc::SimProfile;
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    add_colors(&mut h);
    let env = &mut h.state_mut().doc.scene.environment;
    *env = Default::default();
    env.camera.eye = [0.0, 67.0, -2.0];
    env.camera.target = [0.0, 60.0, 1.0];
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Game));
    let mut look = |case: &str, profile: SimProfile, entities: Vec<Entity>| {
        let app = h.state_mut();
        app.doc.scene.entities = entities;
        let base = trino_core::HwTier::Base;
        app.game_view.set_profile_tier(profile, base, &app.project);
        h.run_steps(6);
        let seen = takes_what_shows(&h, true, case);
        evidence(&mut h, &format!("game-{}.png", case.replace(' ', "-")));
        seen
    };
    let at = [0.0, 60.0, 0.0];
    let mut sheet = painted("sheet", "models/sheet", at, &["red", "blue"]);
    sheet.transform.scale = [-1.0, 1.0, 1.0];
    let pc = look("pc", SimProfile::Native, vec![sheet.clone()]);
    assert!(pc.0 > 50 && pc.1 == 0, "{pc:?}");
    let n64 = look("n64", SimProfile::N64, vec![sheet]);
    assert!(n64.0 == 0 && n64.1 > 50, "the inside: {n64:?}");

    // The camera is in a room, and another one has the red slab: over the
    // blue one, and out of view.
    let room = |name: &str, pos: [f32; 3]| {
        let mut e = Entity::new(name);
        e.transform.pos = pos;
        e.vis = Some(trino_scene::VisComponent::Cell {
            size: [2.0; 3],
            groups: Vec::new(),
            exterior: false,
            environment: None,
        });
        e
    };
    let mut other = room("other", [0.0, 30.0, 0.0]);
    let red = painted("red", "models/slab", [0.0, 32.0, 0.0], &["red", "red"]);
    other.children.push(red);
    let blue = painted("blue", "models/slab", at, &["blue", "blue"]);
    let all = vec![room("room", [0.0, 67.0, -2.0]), other, blue];
    let seen = look("rooms", SimProfile::Native, all);
    assert!(seen.0 == 0 && seen.1 > 50, "{seen:?}");
    leave_temp_project(&repo);
}

/// The lines the Console got since it had `from`.
fn said_since(h: &Harness<'static, App>, from: usize) -> Vec<String> {
    let all = h.state().log.entries.iter().skip(from);
    all.map(|e| e.text.clone()).collect()
}

/// Drop `autumn` at `to`: nothing is written, and the toast has all of
/// `words`.
fn refused(h: &mut Harness<'static, App>, to: egui::Pos2, held: egui::Modifiers, words: &[&str]) {
    let was = (h.state().doc.scene.clone(), h.state().log.entries.len());
    drag_tile(h, "autumn", to, held);
    let lines = said_since(h, was.1);
    let one = |l: &String| words.iter().all(|w| l.contains(w));
    assert!(lines.iter().any(one), "{words:?}: {lines:?}");
    assert_eq!(h.state().doc.scene, was.0, "{words:?}");
}

/// The line around `rect` in `color`, as a row that takes a drop has it.
fn framed(h: &mut Harness<'static, App>, rect: egui::Rect, color: egui::Color32) -> bool {
    let image = h.render().unwrap();
    let y = rect.center().y as u32;
    (rect.min.x as u32..rect.min.x as u32 + 3).any(|x| {
        let p = image.get_pixel(x, y).0;
        let near = |a: u8, b: u8| a.abs_diff(b) < 30;
        near(p[0], color.r()) && near(p[1], color.g()) && near(p[2], color.b())
    })
}

/// Where a drop would paint something else than what is under the pointer, or
/// write what does not show, nothing is written and the reason is said.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_drop_that_would_not_show_is_refused_with_the_reason() {
    use crate::tools::Look;
    use trino_scene::{LodDef, Variant};
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let none = egui::Modifiers::NONE;
    let edit = |h: &mut Harness<'static, App>, f: &dyn Fn(&mut Entity)| {
        let app = h.state_mut();
        f(&mut app.lib.prefabs.get_mut("prefabs/bench").unwrap().root);
        // (A selection of nothing: the frame after it draws the new parts.)
        app.cmds.push(Cmd::Select(None));
        h.run_steps(4);
    };
    let left = on_screen(&h, -1.0, 60.0, 0.0);
    let right = on_screen(&h, 1.0, 60.0, 0.0);
    let (seat_left, seat_right) = (
        on_screen(&h, -1.0, 60.0, 3.0),
        on_screen(&h, 1.0, 60.0, 3.0),
    );

    // The seat has a material on one of its two submeshes.
    edit(&mut h, &|root| {
        let m = root.children[0].model.as_mut().unwrap();
        m.materials = vec!["materials/stone".into(), String::new()];
    });
    let says = ["submesh 0 of `seat`", "prefabs/bench", "open the prefab"];
    refused(&mut h, seat_left, none, &says);
    refused(&mut h, seat_right, egui::Modifiers::ALT, &says);
    drag_tile(&mut h, "autumn", seat_right, none);
    let bench = |h: &Harness<'static, App>| {
        let scene = &h.state().doc.scene;
        scene.get(&find(scene, "bench")).unwrap().prefab.clone()
    };
    assert_eq!(bench(&h).unwrap().overrides.len(), 1, "the other takes one");
    h.state_mut().cmds.push(Cmd::Undo);
    h.run_steps(3);
    assert_eq!(bench(&h).unwrap().overrides.len(), 0);

    // Two seats: the one hit is the second, and an override is the first's.
    edit(&mut h, &|root| {
        root.children[0].model.as_mut().unwrap().materials.clear();
        let mut second = root.children[0].clone();
        root.children[0].transform.pos = [0.0, 0.0, 40.0];
        second.transform.pos = [0.0; 3];
        root.children.push(second);
    });
    let says = ["two parts of prefabs/bench are called `seat`"];
    refused(&mut h, seat_right, none, &says);
    edit(&mut h, &|root| {
        root.children.remove(0);
    });

    // The bench is its parts: a row stands for a root that has no model.
    let filter = |h: &mut Harness<'static, App>, name: &str| {
        h.state_mut().hierarchy_filter = name.into();
        h.run_steps(3);
        let row = h.query_all_by_label_contains(name).map(|n| n.rect());
        row.into_iter()
            .find(|r| r.max.x < 400.0 && r.min.y > 140.0)
            .expect("its row")
    };
    let row = filter(&mut h, "bench");
    let says = [
        "the root of prefabs/bench has no model",
        "one of its parts in the Scene view",
    ];
    refused(&mut h, row.center(), none, &says);
    // It does not light up either, as a row that takes one does.
    let accent = crate::theme::c::ACCENT;
    carry_tile(&mut h, "autumn", row.center(), none);
    assert!(!framed(&mut h, row, accent));
    drop_tile(&mut h, row.center(), none);
    let row = filter(&mut h, "slab");
    carry_tile(&mut h, "autumn", row.center(), none);
    assert!(framed(&mut h, row, accent));
    drop_tile(&mut h, row.center(), none);
    assert_eq!(
        model(&h, "slab").material.as_deref(),
        Some("materials/autumn")
    );
    h.state_mut().cmds.push(Cmd::Undo);
    h.state_mut().hierarchy_filter.clear();
    h.run_steps(3);

    // What the PC draws has its own: the entity's would not show.
    let vary = |h: &mut Harness<'static, App>, f: &dyn Fn(&mut Entity)| {
        let scene = &mut h.state_mut().doc.scene;
        let slab = find(scene, "slab");
        f(scene.get_mut(&slab).unwrap());
        h.run_steps(4);
    };
    vary(&mut h, &|e| {
        e.platforms.pc = Some(Variant {
            material: Some("materials/stone".into()),
            ..Variant::default()
        })
    });
    let says = ["the PC variant of `slab`", "Inspector › Platforms"];
    refused(&mut h, left, egui::Modifiers::ALT, &says);
    let row = filter(&mut h, "slab");
    refused(&mut h, row.center(), none, &says);
    h.state_mut().hierarchy_filter.clear();
    h.run_steps(3);
    // A crate with one surface, and the PC's slab with two.
    vary(&mut h, &|e| {
        e.model.as_mut().unwrap().path = "models/crate".into();
        e.platforms.pc = Some(Variant {
            model: Some("models/slab".into()),
            ..Variant::default()
        })
    });
    let says = ["is another model, models/slab", "Inspector › Platforms"];
    refused(&mut h, right, none, &says);

    // Edges alone, or no model at all.
    for look in [Look::Wireframe, Look::Colliders] {
        h.state_mut().scene_view.tools.look = look;
        h.run_steps(3);
        refused(&mut h, right, none, &["view mode", "Shaded"]);
    }
    h.state_mut().scene_view.tools.look = Look::Shaded;

    // From far it is something else that is drawn.
    let far = |h: &mut Harness<'static, App>, impostor: Option<&str>, path: Option<&str>| {
        vary(h, &|e| {
            e.platforms.pc = None;
            let m = e.model.as_mut().unwrap();
            m.path = "models/slab".into();
            m.materials = vec!["materials/stone".into(); 2];
            m.lod = vec![LodDef {
                distance: 2.0,
                path: path.map(String::from),
                impostor: impostor.map(String::from),
                platforms: Default::default(),
            }]
            .into();
        });
    };
    far(&mut h, None, Some("models/sheet"));
    let near = on_screen(&h, 0.5, 60.0, 0.0);
    refused(&mut h, near, none, &["a lighter model", "hold Alt"]);
    drag_tile(&mut h, "autumn", near, egui::Modifiers::ALT);
    let whole = model(&h, "slab");
    assert_eq!(whole.material.as_deref(), Some("materials/autumn"));
    assert!(whole.materials.is_empty());
    let known = h.state().lib.impostors.keys().next().cloned();
    far(&mut h, Some(&known.expect("a baked impostor")), None);
    refused(&mut h, near, none, &["an impostor", "go nearer"]);
    leave_temp_project(&repo);
}

/// While the scene plays, the Game view shows the game and not the
/// document: nothing there takes a material, and nothing says it would.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_running_game_takes_no_material() {
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let none = egui::Modifiers::NONE;
    // (The two views share their place.)
    let middle = scene_proj(&h).rect.center();
    let app = h.state_mut();
    app.game_view.set_profile_tier(
        trino_platform_pc::SimProfile::Native,
        trino_core::HwTier::Base,
        &app.project,
    );
    let camera = &mut app.doc.scene.environment.camera;
    camera.eye = [-1.0, 67.0, -1.0];
    camera.target = [-1.0, 60.0, 0.0];
    app.cmds.push(Cmd::FocusTab(Tab::Game));
    h.run_steps(4);
    // The outline of the surface it would go on, in the materials' color.
    let outlined = |h: &mut Harness<'static, App>| {
        let image = h.render().unwrap();
        let area = egui::Rect::from_center_size(middle, egui::vec2(560.0, 400.0));
        let c = crate::theme::c::MATERIAL;
        let near = |a: u8, b: u8| a.abs_diff(b) < 12;
        let is = |p: [u8; 4]| near(p[0], c.r()) && near(p[1], c.g()) && near(p[2], c.b());
        let all = image.enumerate_pixels();
        all.filter(|(x, y, p)| area.contains(egui::pos2(*x as f32, *y as f32)) && is(p.0))
            .count()
    };
    let at_rest = outlined(&mut h);
    carry_tile(&mut h, "autumn", middle, none);
    let lit = outlined(&mut h);
    assert!(lit > at_rest + 100, "{at_rest}, then {lit}");
    drop_tile(&mut h, middle, none);
    assert_eq!(model(&h, "slab").materials, ["materials/autumn", ""]);
    h.state_mut().cmds.push(Cmd::Undo);
    h.state_mut().cmds.push(Cmd::PlayHere);
    h.run_steps(6);
    assert!(h.state().game_view.play.is_some());
    let at_rest = outlined(&mut h);
    carry_tile(&mut h, "autumn", middle, none);
    let lit = outlined(&mut h);
    assert!(lit <= at_rest + 20, "{at_rest}, then {lit}");
    drop_tile(&mut h, middle, none);
    refused(&mut h, middle, none, &["the game running", "stop it"]);
    assert!(model(&h, "slab").materials.is_empty());
    h.state_mut().cmds.push(Cmd::StopPlayHere);
    h.run_steps(4);
    drag_tile(&mut h, "autumn", middle, none);
    assert_eq!(model(&h, "slab").materials, ["materials/autumn", ""]);
    leave_temp_project(&repo);
}

/// The Inspector of an instance takes a material on a part, here or in the
/// prefab.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_fields_of_a_prefabs_parts_take_a_drop() {
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let none = egui::Modifiers::NONE;
    let bench = find(&h.state().doc.scene, "bench");
    h.state_mut().cmds.push(Cmd::Select(Some(bench.clone())));
    h.run_steps(4);
    let own = |h: &Harness<'static, App>| {
        let e = h.state().doc.scene.get(&bench).unwrap();
        let all = &e.prefab.as_ref().unwrap().overrides;
        let of = |o: &trino_scene::Override| (o.target.clone(), o.material.clone());
        all.iter().map(of).collect::<Vec<_>>()
    };
    let parts = |h: &Harness<'static, App>| {
        let root = &h.state().lib.prefabs["prefabs/bench"].root;
        root.children[0].model.clone().unwrap().material
    };
    let field = h.get_by_label("Material of seat here").rect().center();
    drag_tile(&mut h, "autumn", field, none);
    let here = vec![("seat".to_string(), Some("materials/autumn".to_string()))];
    assert_eq!(own(&h), here);
    assert_eq!(parts(&h), None);

    click(&mut h, "Edit parts (all instances)");
    let header = |h: &Harness<'static, App>| {
        let all = h.query_all_by_label("seat").map(|n| n.rect());
        all.max_by(|a, b| a.min.y.total_cmp(&b.min.y)).unwrap()
    };
    let at = header(&h).center();
    h.hover_at(at);
    h.run_steps(1);
    h.drag_at(at);
    h.run_steps(1);
    h.drop_at(at);
    h.run_steps(4);
    evidence(&mut h, "prefab-parts.png");
    let field = h.get_by_label("Material of the prefab's seat");
    field.scroll_to_me();
    h.run_steps(4);
    let field = h.get_by_label("Material of the prefab's seat");
    let to = field.rect().center();
    drag_tile(&mut h, "stone", to, none);
    assert_eq!(parts(&h).as_deref(), Some("materials/stone"));
    assert_eq!(own(&h), here, "the instance keeps its own");
    leave_temp_project(&repo);
}

/// A thumbnail shows each submesh in its material, as the views do.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_thumbnail_has_the_materials_of_its_submeshes() {
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    add_colors(&mut h);
    let app = h.state_mut();
    let slab = painted("slab", "models/slab", [0.0; 3], &["red", "blue"]);
    app.doc.scene.entities = vec![slab];
    h.run_steps(3);
    let app = h.state_mut();
    let image = app.thumbs.items(&app.resolved.items, &app.project);
    let count = |f: fn(&egui::Color32) -> bool| image.pixels.iter().filter(|p| f(p)).count();
    let red = count(|p| p.r() > 170 && p.b() < 90);
    let blue = count(|p| p.b() > 170 && p.r() < 90);
    assert!(red > 100 && blue > 100, "{red} red, {blue} blue");
    leave_temp_project(&repo);
}

/// `[models.x] maps` (issue #365) shows as its text says, though a line
/// changed there may bake no other byte of the model.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_maps_of_a_model_follow_the_manifest() {
    let Some((mut h, tmp, repo)) = slab_app() else {
        return;
    };
    let assets = tmp.path().join("assets");
    let flat = [128, 128, 255, 255].repeat(8 * 8);
    for name in ["wall_n", "tile_n"] {
        let png = trino_asset_pipeline::font::encode_png(8, 8, &flat).unwrap();
        std::fs::write(assets.join(format!("shared/sprites/{name}.png")), png).unwrap();
    }
    let file = assets.join("manifest.toml");
    let before = std::fs::read_to_string(&file).unwrap();
    let mut shown = |maps: &str| {
        let slab = "file = \"models/slab.gltf\"\n";
        let text = before.replace(slab, &format!("{slab}{maps}"));
        let sprites = ["wall_n", "tile_n"]
            .map(|n| format!("\n[sprites.{n}]\nfile = \"sprites/{n}.png\"\nkind = \"normal\"\n"));
        std::fs::write(&file, text + &sprites.concat()).unwrap();
        h.run_steps(3);
        let app = h.state();
        let items = app.resolved.items.iter().filter(|i| i.name == "slab");
        let sets = items.map(|i| i.sets.clone()).next().unwrap();
        let normal = |s: Option<trino_core::Surface>| s.map(|s| s.maps.normal);
        let known = app.lib.model_maps.contains_key("models/slab");
        (known, sets.into_iter().map(normal).collect::<Vec<_>>())
    };
    let id = trino_core::SpriteId::from_path;
    assert_eq!(shown(""), (false, vec![]));
    let maps = "maps = { left = { normal = \"sprites/wall_n\" } }\n";
    let wall = vec![Some(id("sprites/wall_n")), None];
    assert_eq!(shown(maps), (true, wall));
    // By the material's place in the file, and another picture.
    let maps = "maps = { \"#1\" = { normal = \"sprites/tile_n\" } }\n";
    let tile = vec![None, Some(id("sprites/tile_n"))];
    assert_eq!(shown(maps), (true, tile.clone()));
    // A line half typed changes nothing.
    assert_eq!(shown("maps = { left = \n"), (true, tile));
    assert_eq!(shown(""), (false, vec![]));
    leave_temp_project(&repo);
}

/// A material is on a model and not in the scene: its tile is dragged, and
/// offers nothing else.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_material_tile_is_dragged_and_not_added() {
    // (Frames of 1/60 s: at the default step two clicks are no double click.)
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_timed(size, 1.0 / 60.0, |_, _| {}) else {
        return;
    };
    let button = |h: &mut Harness<'static, App>, at, button, pressed| {
        h.event(egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    };
    // What the tile says, what a double click on it does, and its menu.
    let mut ask = |tab: AssetTab, tile: &str| {
        h.state_mut().assets_tab = tab;
        h.state_mut().assets_filter = tile.into();
        // (A second after the clicks before, or these go on from them; and
        // long enough on the tile for its tooltip.)
        h.run_steps(90);
        let at = assets_label(&h, tile).center() + egui::vec2(0.0, -40.0);
        h.hover_at(at);
        h.run_steps(60);
        let adds = h.query_by_label_contains("Double-click to add").is_some();
        let drags = h.query_by_label_contains("Drag onto a surface").is_some();
        let was = (h.state().doc.scene.clone(), h.state().log.entries.len());
        for pressed in [true, false, true, false] {
            button(&mut h, at, egui::PointerButton::Primary, pressed);
        }
        h.run_steps(4);
        let added = h.state().doc.scene != was.0;
        let lines = said_since(&h, was.1);
        button(&mut h, at, egui::PointerButton::Secondary, true);
        button(&mut h, at, egui::PointerButton::Secondary, false);
        h.run_steps(3);
        h.get_by_label_contains("Copy logical path");
        // (The Inspector has a button of that name for what can be added.)
        let mut offers = h.query_all_by_label_contains("Add to scene");
        let menu = offers.next().is_some();
        drop(offers);
        egui::Popup::close_all(&h.ctx);
        h.run_steps(2);
        (adds, drags, added, menu, lines)
    };
    let (adds, drags, added, menu, _) = ask(AssetTab::Models, "crate");
    assert_eq!((adds, drags, added, menu), (true, false, true, true));
    let (adds, drags, added, menu, lines) = ask(AssetTab::Materials, "autumn");
    assert_eq!((adds, drags, added, menu), (false, true, false, false));
    assert_eq!(lines, [""; 0], "nothing failed");
    leave_temp_project(&repo);
}

/// The library reads a folder with any name, and a new material can be made
/// in it; the dialog opens with nothing to complain about.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_new_material_goes_in_any_folder_there_is() {
    let Some((mut h, tmp, repo)) = slab_app_with(&["Old Props/v1.2/bark"]) else {
        return;
    };
    click(&mut h, "v1.2 1");
    let folder = &h.state().assets_folders[&AssetTab::Materials];
    assert_eq!(folder, "Old Props/v1.2");
    let plus = |h: &Harness<'static, App>| {
        let on_bar = |r: &egui::Rect| r.min.y > 760.0 && r.max.y < 860.0;
        let all = h.query_all_by_label(crate::theme::icon::PLUS);
        all.map(|n| n.rect()).find(on_bar).expect("the button")
    };
    let at = plus(&h).center();
    h.hover_at(at);
    h.run_steps(1);
    h.drag_at(at);
    h.drop_at(at);
    h.run_steps(4);
    h.get_by_label_contains("New material");
    evidence(&mut h, "new-material-in-a-folder.png");
    let wrong =
        |h: &Harness<'static, App>| h.query_by_label_contains("lowercase letters").is_some();
    assert!(!wrong(&h), "as it opens");
    // A new name keeps the rule.
    h.event(egui::Event::Text("Moss".into()));
    h.run_steps(3);
    assert!(wrong(&h));
    h.key_press_modifiers(egui::Modifiers::NONE, egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_some(), "not made");
    for _ in 0..4 {
        h.key_press(egui::Key::Backspace);
    }
    h.event(egui::Event::Text("moss".into()));
    h.run_steps(3);
    assert!(!wrong(&h));
    h.key_press(egui::Key::Enter);
    h.run_steps(12);
    assert!(h.state().dialog.is_none(), "made");
    let file = "assets/materials/Old Props/v1.2/moss.material.ron";
    assert!(tmp.path().join(file).is_file());
    let made = "materials/Old Props/v1.2/moss";
    assert!(h.state().lib.materials.contains_key(made));
    leave_temp_project(&repo);
}

/// A material that says `decal`, dropped on a surface, is a projector on it
/// (issue #373): the model keeps its own.
#[test]
#[ignore = "headless GPU UI test; run serially with --ignored --test-threads=1"]
fn a_decal_material_dropped_on_a_surface_is_a_new_projector() {
    let Some((mut h, _tmp, repo)) = slab_app() else {
        return;
    };
    let stone = "materials/stone";
    let def = h.state_mut().lib.materials.get_mut(stone).unwrap();
    def.decal = true;
    // (A texture of a group that is not `boot`'s.)
    def.texture = Some("sprites/decal_marks".into());
    h.run_steps(3);
    let requires = |h: &Harness<'static, App>| h.state().doc.scene.requires.clone();
    let loaded = requires(&h);
    assert!(!loaded.iter().any(|g| g == "decal_marks"), "{loaded:?}");
    let before = h.state().doc.scene.entities.len();
    let on_slab = on_screen(&h, -1.0, 60.0, 0.0);
    drag_tile(&mut h, "stone", on_slab, egui::Modifiers::NONE);
    let scene = &h.state().doc.scene;
    assert_eq!(scene.entities.len(), before + 1);
    let mark = scene.entities.last().unwrap();
    let decal = mark.decal.as_ref().expect("a decal");
    assert_eq!(decal.material, stone);
    assert_eq!(mark.fixed, Some(true));
    // It looks down into the top of the slab, and sits on it.
    assert_eq!(mark.transform.rot, [-90.0, 0.0, 0.0]);
    assert!(
        (mark.transform.pos[1] - 60.0).abs() < 1e-3,
        "{:?}",
        mark.transform.pos
    );
    assert_eq!(model(&h, "slab").material, None);
    // The slab was not static, and a decal is cut from static surfaces: it
    // is now, in the same step.
    let slab = |h: &Harness<'static, App>| {
        let found = h
            .state()
            .doc
            .scene
            .entities
            .iter()
            .find(|e| e.name == "slab");
        found.unwrap().fixed
    };
    assert_eq!(slab(&h), Some(true));
    // And the scene loads the group of the mark's texture.
    assert!(requires(&h).iter().any(|g| g == "decal_marks"));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert_eq!(h.state().doc.scene.entities.len(), before);
    assert_eq!(slab(&h), None);
    assert_eq!(requires(&h), loaded);
    // With Shift it is the model's material, as any other.
    drag_tile(&mut h, "stone", on_slab, egui::Modifiers::SHIFT);
    assert_eq!(h.state().doc.scene.entities.len(), before);
    // (The submesh's, or the whole model's where it has one.)
    let put = format!("{:?}", model(&h, "slab"));
    assert!(put.contains(stone), "{put}");
    // On a door's leaf there is no mark to make: it would stay behind.
    let scene = &mut h.state_mut().doc.scene;
    let slab = scene.entities.iter_mut().find(|e| e.name == "slab");
    slab.unwrap().tags = vec!["leaf:front".into()];
    h.run_steps(4);
    drag_tile(&mut h, "stone", on_slab, egui::Modifiers::NONE);
    assert_eq!(h.state().doc.scene.entities.len(), before);
    leave_temp_project(&repo);
}

/// Issue #369: a model on a trim sheet offers its layout's other sheets and
/// no other texture; picking one is a material change, and on a prefab
/// instance the usual override.
#[test]
#[ignore = "GPU + cwd/env mutation; run with --ignored --test-threads=1"]
fn a_trim_sheet_is_swapped_for_another_of_its_layout() {
    let setup = |repo: &std::path::Path, project: &std::path::Path| {
        let scene = std::fs::read_to_string(repo.join("scenes/trim-doorway.scene.ron")).unwrap();
        let bare = "(name: \"bare\", model: Some((path: \"models/trim_doorway\"))),";
        let scene = scene.replacen(
            "    entities: [\n",
            &format!("    entities: [\n        {bare}\n"),
            1,
        );
        std::fs::write(project.join("scenes/showcase.scene.ron"), scene).unwrap();
    };
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, setup) else {
        return;
    };
    let path_of = |h: &Harness<'static, App>, name: &str| {
        let scene = &h.state().doc.scene;
        vec![scene.entities.iter().position(|e| e.name == name).unwrap()]
    };

    // The entity: its material changes.
    let bare = path_of(&h, "bare");
    h.state_mut().cmds.push(Cmd::Select(Some(bare.clone())));
    h.run_steps(4);
    pick(&mut h, "Trim sheet", "trim_wood");
    let material = |h: &Harness<'static, App>| {
        let e = h.state().doc.scene.get(&bare).unwrap();
        e.model.as_ref().unwrap().material.clone()
    };
    assert_eq!(material(&h).as_deref(), Some("materials/trim-wood"));
    // No other texture of the project is offered.
    press(&mut h, egui::accesskit::Role::ComboBox, "Trim sheet");
    assert!(h.query_by_label("trim_stone").is_some());
    assert!(h.query_by_label("tex_planks").is_none());
    egui::Popup::close_all(&h.ctx);
    h.run_steps(3);
    // Back to the model's own sheet: the shipped stone material.
    pick(&mut h, "Trim sheet", "trim_stone");
    assert_eq!(material(&h).as_deref(), Some("materials/trim-stone"));

    // The prefab instance: an override, and none for the prefab's own.
    let stone = path_of(&h, "stone");
    h.state_mut().cmds.push(Cmd::Select(Some(stone.clone())));
    h.run_steps(4);
    let overrides = |h: &Harness<'static, App>| {
        let e = h.state().doc.scene.get(&stone).unwrap();
        e.prefab.as_ref().unwrap().overrides.clone()
    };
    pick(&mut h, "Trim sheet", "trim_wood");
    assert_eq!(overrides(&h).len(), 1);
    assert_eq!(
        overrides(&h)[0].material.as_deref(),
        Some("materials/trim-wood")
    );
    evidence(&mut h, "trim-sheet-swap.png");
    pick(&mut h, "Trim sheet", "trim_stone");
    assert!(overrides(&h).is_empty(), "{:?}", overrides(&h));
    leave_temp_project(&repo);
}

/// A model with two submeshes has a sheet per slot, written to `materials`.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_trim_sheet_is_swapped_slot_by_slot() {
    let setup = |repo: &std::path::Path, project: &std::path::Path| {
        write_models(project);
        let scene = std::fs::read_to_string(repo.join("scenes/trim-doorway.scene.ron")).unwrap();
        let slab = "(name: \"slab\", model: Some((path: \"models/slab\", \
                    materials: [\"materials/trim-stone\", \"materials/trim-wood\"]))),";
        let scene = scene.replacen(
            "    entities: [\n",
            &format!("    entities: [\n        {slab}\n"),
            1,
        );
        std::fs::write(project.join("scenes/showcase.scene.ron"), scene).unwrap();
    };
    let size = egui::vec2(1600.0, 940.0);
    let Some((mut h, _tmp, repo)) = temp_project_app_with(size, setup) else {
        return;
    };
    let path = find(&h.state().doc.scene, "slab");
    h.state_mut().cmds.push(Cmd::Select(Some(path)));
    h.run_steps(4);
    let slots = |h: &Harness<'static, App>| {
        let m = model(h, "slab");
        assert_eq!(m.material, None);
        m.materials
    };
    pick(&mut h, "Sheet 2", "trim_stone");
    assert_eq!(slots(&h), ["materials/trim-stone", "materials/trim-stone"]);
    pick(&mut h, "Sheet 1", "trim_wood");
    assert_eq!(slots(&h), ["materials/trim-wood", "materials/trim-stone"]);
    evidence(&mut h, "trim-sheet-slots.png");
    leave_temp_project(&repo);
}

const LATE_LAYOUT: &str = r#"(size: (64, 64), density: 64,
    strips: [(name: "a", y: 0, h: 64, pad: 4)], sheets: ["sprites/late"])"#;

/// Issue #369: a project's first layout reaches an editor already open, its
/// folder not there when it started.
#[test]
#[ignore = "GPU + cwd/env mutation; run with --ignored --test-threads=1"]
fn a_first_trim_layout_reaches_an_open_editor() {
    let setup = |_: &std::path::Path, project: &std::path::Path| {
        std::fs::remove_dir_all(project.join("assets/trims")).unwrap();
    };
    let Some((mut h, tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 940.0), setup) else {
        return;
    };
    assert!(h.state().project.trims.is_empty());
    let folder = tmp.path().join("assets/trims");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("late.trim.ron"), LATE_LAYOUT).unwrap();
    wait_for(&mut h, "the new layout", |app| app.project.trims.len() == 1);
    // And its folder is watched from then on.
    std::fs::write(
        folder.join("more.trim.ron"),
        LATE_LAYOUT.replace("late", "more"),
    )
    .unwrap();
    wait_for(&mut h, "a second layout", |app| {
        app.project.trims.len() == 2
    });
    leave_temp_project(&repo);
}

/// Issue #367: so does a project's first surface palette.
#[test]
#[ignore = "GPU + cwd/env mutation; run with --ignored --test-threads=1"]
fn a_first_surface_palette_reaches_an_open_editor() {
    let setup = |_: &std::path::Path, project: &std::path::Path| {
        let _ = std::fs::remove_dir_all(project.join("assets/surfaces"));
    };
    let Some((mut h, tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 940.0), setup) else {
        return;
    };
    let palette = r#"(version: 1,
        entries: [(index: 0, name: "plaster", color: "sprites/p")], tints: [])"#;
    let folder = tmp.path().join("assets/surfaces");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("late.palette.ron"), palette).unwrap();
    let has = |app: &App, name: &str| app.lib.surface_palettes.contains_key(name);
    wait_for(&mut h, "the new palette", |app| has(app, "surfaces/late"));
    // And its folder is watched from then on.
    std::fs::write(folder.join("more.palette.ron"), palette).unwrap();
    wait_for(&mut h, "a second palette", |app| has(app, "surfaces/more"));
    leave_temp_project(&repo);
}

/// Issue #369: a layout broken before the editor opened is said in the
/// Console, as no event will say it.
#[test]
#[ignore = "GPU + cwd/env mutation; run with --ignored --test-threads=1"]
fn a_trim_layout_broken_at_start_is_said() {
    let setup = |_: &std::path::Path, project: &std::path::Path| {
        std::fs::write(project.join("assets/trims/bad.trim.ron"), "(size: (1, 1)").unwrap();
    };
    let Some((h, _tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 940.0), setup) else {
        return;
    };
    let said = h.state().log.entries.iter();
    assert!(
        said.into_iter().any(|e| e.text.contains("bad.trim.ron")),
        "the Console does not name the file"
    );
    leave_temp_project(&repo);
}
