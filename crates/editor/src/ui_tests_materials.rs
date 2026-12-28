//! Materials and the asset browser (issue #336): a material dragged from
//! Assets onto a surface in the Scene view, a slot of the Inspector and a
//! row of the Hierarchy; one material per submesh; the folder tree.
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
    assets_label, click, evidence, find, leave_temp_project, pick, temp_project_app_with,
};
use crate::ui_tests_shell::scene_proj;

/// A 4 x 2 m slab facing up in two materials: `left` (x < 0), `right`.
fn write_slab(project: &std::path::Path) {
    let mut bin: Vec<u8> = Vec::new();
    let xs = [(-2.0f32, 0.0f32), (0.0, 2.0)];
    for (a, b) in xs {
        for p in [[a, 0.0, -1.0], [a, 0.0, 1.0], [b, 0.0, 1.0], [b, 0.0, -1.0]] {
            p.iter().for_each(|v| bin.extend(v.to_le_bytes()));
        }
    }
    for _ in 0..4 {
        [0.0f32, 1.0, 0.0]
            .iter()
            .for_each(|v| bin.extend(v.to_le_bytes()));
    }
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend(i.to_le_bytes());
    }
    let dir = project.join("assets/shared/models");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("slab.bin"), &bin).unwrap();
    let gltf = format!(
        r#"{{"asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [0]}}],
"nodes": [{{"mesh": 0}}],
"materials": [{{"name": "left"}}, {{"name": "right"}}],
"meshes": [{{"primitives": [
  {{"attributes": {{"POSITION": 0, "NORMAL": 2}}, "indices": 3, "material": 0}},
  {{"attributes": {{"POSITION": 1, "NORMAL": 2}}, "indices": 3, "material": 1}}]}}],
"buffers": [{{"uri": "slab.bin", "byteLength": {}}}],
"bufferViews": [
  {{"buffer": 0, "byteOffset": 0, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 48, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 96, "byteLength": 48}},
  {{"buffer": 0, "byteOffset": 144, "byteLength": 12}}],
"accessors": [
  {{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-2, 0, -1], "max": [0, 0, 1]}},
  {{"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, -1], "max": [2, 0, 1]}},
  {{"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC3"}},
  {{"bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR"}}]}}"#,
        bin.len()
    );
    std::fs::write(dir.join("slab.gltf"), gltf).unwrap();
    let manifest = project.join("assets/manifest.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str("\n[models.slab]\nfile = \"models/slab.gltf\"\nsubmeshes = true\n");
    std::fs::write(&manifest, text).unwrap();
}

/// The editor on a project with the slab high above everything, seen from
/// above: as an entity, and as the part `Bench/seat` of the prefab `bench`.
fn slab_app() -> Option<(Harness<'static, App>, tempfile::TempDir, std::path::PathBuf)> {
    let (mut h, tmp, repo) = temp_project_app_with(egui::vec2(1600.0, 1000.0), |_, p| {
        write_slab(p);
        // Materials in folders, next to the ones that are in none.
        for name in ["props/metal/rust", "props/bark", "walls/brick"] {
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
/// (Searched for first: the grid scrolls.)
fn drag_tile(h: &mut Harness<'static, App>, tile: &str, to: egui::Pos2, held: egui::Modifiers) {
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
    tx.send(vec![trino_core::asset_id("models/slab")]).unwrap();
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
        MaterialDef::default(),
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
