//! The Assets tab on a project of hundreds of assets (issue #412): it lays out
//! the cards in view, and everything a card does is done with one that was not
//! in view before. The project is generated (`crate::large_project`).
//!
//! ```text
//! cargo test -p trino-editor ui_tests_assets -- --ignored --test-threads=1
//! ```

use eframe::egui::{self, Modifiers, Pos2, Rect, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::{App, AssetSel, Cmd, Tab};
use crate::large_project::{self, Sizes};
use crate::panels::assets::{AssetTab, card_id};
use crate::ui_tests::{evidence, leave_temp_project, temp_project_app_with};

const SIZES: Sizes = Sizes {
    models: 600,
    sprites: 300,
    materials: 200,
    prefabs: 100,
};

/// A card far down the Models tab: what it says, and its asset.
const FAR: &str = "set-05/box-0577";
const FAR_MODEL: &str = "models/set-05/box-0577";

/// The editor on a generated project of `sizes`.
fn project(sizes: Sizes) -> Option<(Harness<'static, App>, tempfile::TempDir)> {
    let dir = large_project::temp_dir();
    large_project::generate(dir.path(), sizes);
    let mut h = large_project::open(dir.path(), Some("scenes/main.scene.ron"))?;
    h.run_steps(4);
    Some((h, dir))
}

fn leave() {
    crate::ui_tests::leave_temp_project(&large_project::repo());
}

fn grid(h: &Harness<'static, App>) -> Rect {
    h.state().assets_listing.area.expect("the grid was drawn")
}

/// Where the picture of the card that says `name` is, when it is in view. (The
/// bottom panel is shorter than a card here: the picture is what a hand takes.)
fn seen(h: &Harness<'static, App>, name: &str) -> Option<Pos2> {
    let grid = grid(h).shrink(4.0);
    // (The picture is 44 above the middle of its 88, and the name under it.)
    h.query_all_by_label(name)
        .map(|n| n.rect())
        .map(|label| Pos2::new(label.center().x, label.min.y - 48.0))
        .find(|picture| grid.contains(*picture))
}

/// Whether a card says `name`, in view or not. (The Inspector, right of the
/// tab, says the name of the asset selected.)
fn laid(h: &Harness<'static, App>, name: &str) -> bool {
    let right = grid(h).right();
    h.query_all_by_label(name)
        .any(|n| n.rect().center().x < right)
}

/// Turn the wheel over the grid, `by` points down.
fn wheel(h: &mut Harness<'static, App>, by: f32) {
    let at = grid(h).center();
    h.hover_at(at);
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -by),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(20);
}

/// Scroll down until the card that says `name` is in view.
fn scroll_to(h: &mut Harness<'static, App>, name: &str) -> Pos2 {
    for _ in 0..200 {
        if let Some(at) = seen(h, name) {
            h.hover_at(at);
            h.run_steps(2);
            return at;
        }
        wheel(h, 80.0);
    }
    panic!("no card `{name}` however far the grid goes");
}

fn click_at(h: &mut Harness<'static, App>, at: Pos2, button: egui::PointerButton) {
    h.hover_at(at);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(3);
}

/// Take what is at `from` and go to `to`, the button held.
fn carry(h: &mut Harness<'static, App>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
}

fn let_go(h: &mut Harness<'static, App>, at: Pos2) {
    h.drop_at(at);
    h.run_steps(4);
}

fn entities_of(h: &Harness<'static, App>, model: &str) -> usize {
    let scene = &h.state().doc.scene;
    let mut n = 0;
    scene.walk(|_, e| n += usize::from(e.model.as_ref().is_some_and(|m| m.path == model)));
    n
}

fn scene_view(h: &Harness<'static, App>) -> Rect {
    crate::ui_tests_shell::scene_proj(h).rect
}

/// A frame lays out the cards in view, whatever the project has, and makes the
/// tab's list again only when something it is made from changed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_frame_lays_out_the_cards_in_view_and_keeps_the_list() {
    let mut cards = Vec::new();
    for models in [300, 1200] {
        let Some((mut h, _dir)) = project(Sizes {
            models,
            sprites: 8,
            materials: 4,
            prefabs: 2,
        }) else {
            return;
        };
        h.step();
        let tally = h.state().tally;
        assert_eq!((tally.listed, tally.filtered), (0, 0), "{models}");
        // (Two rows in view and one on each side, seven to a row.)
        assert!((7..=49).contains(&tally.cards), "{models}: {}", tally.cards);
        cards.push(tally.cards);
        // A search chooses again, once; the list stays.
        h.state_mut().assets_filter = "box-00".into();
        h.step();
        let tally = h.state().tally;
        assert_eq!((tally.listed, tally.filtered), (0, 1));
        h.step();
        let tally = h.state().tally;
        assert_eq!((tally.listed, tally.filtered), (0, 0));
        // A bake is another list.
        h.state_mut().project.reload(None).unwrap();
        h.step();
        let tally = h.state().tally;
        assert_eq!((tally.listed, tally.filtered), (1, 1));
        drop(h);
        leave();
    }
    assert_eq!(cards[0], cards[1], "as many with four times the models");
}

/// The search, the folders and the group chips reach cards that were nowhere,
/// and a screen reader has their names.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_card_out_of_view_is_found_by_search_folder_and_group() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    assert!(h.query_by_label(FAR).is_none(), "not laid out");
    h.state_mut().assets_filter = "0577".into();
    h.run_steps(3);
    let at = seen(&h, FAR).expect("the search shows it");
    click_at(&mut h, at, egui::PointerButton::Primary);
    assert_eq!(h.state().asset_sel, Some(AssetSel::Model(FAR_MODEL.into())));
    h.state_mut().assets_filter.clear();
    h.run_steps(3);

    // Its folder, from the tree: it is named from there on.
    let folder = (h.query_all_by_label_contains(" set-05 100"))
        .next()
        .expect("the folder's row");
    folder.scroll_to_me();
    h.run_steps(20);
    h.query_all_by_label_contains(" set-05 100")
        .next()
        .unwrap()
        .click();
    h.run_steps(3);
    assert!(seen(&h, "box-0500").is_some(), "the folder's first");
    assert!(!laid(&h, "box-0577"));
    scroll_to(&mut h, "box-0577");

    // A group: one model in ten.
    h.state_mut().assets_folders.clear();
    h.run_steps(2);
    let chip = h.get_by_label("level 60").rect().center();
    click_at(&mut h, chip, egui::PointerButton::Primary);
    assert_eq!(h.state().groups.filter.as_deref(), Some("level"));
    scroll_to(&mut h, "set-05/box-0579");
    assert!(!laid(&h, "set-05/box-0577"));
    drop(h);
    leave();
}

/// A card scrolled to is selected by a click, added by two, and has its menu,
/// which stays while the wheel turns.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_card_scrolled_to_takes_the_mouse() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    let at = scroll_to(&mut h, FAR);
    click_at(&mut h, at, egui::PointerButton::Primary);
    let chosen = Some(AssetSel::Model(FAR_MODEL.into()));
    assert_eq!(h.state().asset_sel, chosen);
    // (The Inspector shows it.)
    h.get_by_label_contains("models/set-05/box-0577");
    assert_eq!(entities_of(&h, FAR_MODEL), 0);
    for _ in 0..2 {
        click_at(&mut h, at, egui::PointerButton::Primary);
    }
    assert!(entities_of(&h, FAR_MODEL) >= 1, "a double click adds it");

    let had = entities_of(&h, FAR_MODEL);
    let at = scroll_to(&mut h, FAR);
    click_at(&mut h, at, egui::PointerButton::Secondary);
    h.get_by_label_contains("Copy logical path");
    // The card goes out of view under the menu, which stays.
    wheel(&mut h, -600.0);
    assert!(seen(&h, FAR).is_none());
    // (The Inspector has a button of the same name: the menu's is where the
    // card was.)
    h.query_all_by_label_contains("Add to scene")
        .min_by(|a, b| {
            let from = |r: Rect| r.center().distance(at);
            from(a.rect()).total_cmp(&from(b.rect()))
        })
        .expect("the menu's")
        .click();
    h.run_steps(3);
    assert_eq!(entities_of(&h, FAR_MODEL), had + 1);
    drop(h);
    leave();
}

/// A card scrolled to is carried out of the tab: to the Scene view, to a group
/// chip, and a material to the Inspector. Its label follows the pointer even
/// when the card is no longer there.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_card_scrolled_to_is_dragged_out_of_the_tab() {
    let Some((mut h, dir)) = project(SIZES) else {
        return;
    };
    let from = scroll_to(&mut h, FAR);
    let to = scene_view(&h).center();
    carry(&mut h, from, to);
    // (The generated models are fake objects.)
    let carried = format!("{} {FAR_MODEL}", crate::theme::icon::GHOST);
    h.get_by_label(&carried);
    let_go(&mut h, to);
    assert_eq!(entities_of(&h, FAR_MODEL), 1);
    assert!(h.query_by_label(&carried).is_none());

    // The list changes under the drag: the card goes, the drag does not. (The
    // wheel does not turn the grid while something is carried.)
    let from = scroll_to(&mut h, FAR);
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    h.hover_at(from + egui::vec2(30.0, 0.0));
    h.run_steps(2);
    h.state_mut().assets_filter = "box-00".into();
    h.run_steps(2);
    assert!(!laid(&h, FAR));
    h.get_by_label(&carried);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
    let_go(&mut h, to);
    assert_eq!(entities_of(&h, FAR_MODEL), 2);
    h.state_mut().assets_filter.clear();
    h.run_steps(3);

    // A group's chip.
    let from = scroll_to(&mut h, FAR);
    let chip = h.get_by_label("level 60").rect().center();
    carry(&mut h, from, chip);
    let_go(&mut h, chip);
    assert_eq!(h.state().groups.of(FAR_MODEL), ["level"]);
    assert!(h.query_by_label("level 61").is_some(), "the chip counts it");
    let manifest = std::fs::read_to_string(dir.path().join("assets/manifest.toml")).unwrap();
    let own =
        "[models.\"set-05/box-0577\"]\nfile = \"models/shape-1.prim.ron\"\ngroups = [\"level\"]";
    assert!(manifest.contains(own));

    // A material, onto the Inspector's list of the entity's.
    let part = h.state().doc.scene.entities[0].clone();
    h.state_mut().cmds.push(Cmd::Select(Some(vec![0])));
    h.state_mut().assets_tab = AssetTab::Materials;
    h.run_steps(4);
    let name = "set-01/paint-0199";
    let from = scroll_to(&mut h, name);
    let to = h.get_by_role_and_label(Role::ComboBox, "Material");
    let to = to.rect().center();
    carry(&mut h, from, to);
    let_go(&mut h, to);
    let now = h.state().doc.scene.get(&[0]).unwrap().clone();
    assert_eq!(now.name, part.name);
    assert_eq!(
        now.model.and_then(|m| m.material).as_deref(),
        Some("materials/set-01/paint-0199")
    );
    drop(h);
    leave();
}

/// The Tab key walks from card to card past the ones in view, which scrolls to
/// them; Enter chooses. The card with the keyboard keeps it while the wheel
/// turns.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_keyboard_reaches_a_card_out_of_view() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    let card = |i: usize| {
        let path = large_project::model(i);
        card_id(AssetTab::Models, path.trim_start_matches("models/"))
    };
    let name = |i: usize| {
        large_project::model(i)
            .trim_start_matches("models/")
            .to_string()
    };
    assert!(seen(&h, &name(90)).is_none());
    h.ctx.memory_mut(|m| m.request_focus(card(0)));
    h.run_steps(2);
    for i in 1..=90 {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(h.ctx.memory(|m| m.focused()), Some(card(i)), "Tab {i}");
    }
    h.run_steps(20);
    assert!(seen(&h, &name(90)).is_some(), "the grid went with it");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let chosen = AssetSel::Model(large_project::model(90));
    assert_eq!(h.state().asset_sel, Some(chosen));

    // Back.
    for i in (30..90).rev() {
        h.key_press_modifiers(Modifiers::SHIFT, egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(
            h.ctx.memory(|m| m.focused()),
            Some(card(i)),
            "Shift+Tab {i}"
        );
    }
    h.run_steps(20);
    assert!(seen(&h, &name(30)).is_some());

    // The wheel takes it out of view: it keeps the keyboard.
    wheel(&mut h, 900.0);
    assert!(seen(&h, &name(30)).is_none());
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(card(30)));
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let chosen = AssetSel::Model(large_project::model(30));
    assert_eq!(h.state().asset_sel, Some(chosen));
    drop(h);
    leave();
}

/// Frames until none makes a picture, each no more than a frame's share.
fn settle(h: &mut Harness<'static, App>) -> usize {
    let (mut still, mut made) = (0, 0);
    while still < 5 {
        h.step();
        let pictures = h.state().tally.pictures;
        assert!(pictures <= 4, "{pictures} pictures in one frame");
        made += pictures;
        still = if pictures == 0 { still + 1 } else { 0 };
    }
    made
}

fn model_picture(h: &Harness<'static, App>, logical: &str) -> Option<egui::TextureId> {
    let thumb = h.state().project.models[logical].thumb.as_ref();
    thumb.map(egui::TextureHandle::id)
}

fn models_with_pictures(h: &Harness<'static, App>) -> usize {
    let models = h.state().project.models.values();
    models.filter(|m| m.thumb.is_some()).count()
}

/// Pictures are made for the cards in view and no others, a few per frame,
/// and kept: on every tab that has them.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn pictures_are_made_for_the_cards_in_view_and_kept() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    settle(&mut h);
    let shown = models_with_pictures(&h);
    // (A row of seven in view, and the edge of the next.)
    assert!((7..=21).contains(&shown), "{shown} of 600 models");
    assert_eq!(model_picture(&h, FAR_MODEL), None);
    let first = model_picture(&h, &large_project::model(0));
    assert!(first.is_some());

    scroll_to(&mut h, FAR);
    settle(&mut h);
    assert!(model_picture(&h, FAR_MODEL).is_some());
    assert_eq!(model_picture(&h, &large_project::model(0)), first, "kept");
    // (The wheel went through: what was passed by was never all asked for.)
    assert!(models_with_pictures(&h) < 600);
    // Back up, nothing is made again.
    wheel(&mut h, -100_000.0);
    assert_eq!(settle(&mut h), 0);

    for (tab, all) in [
        (AssetTab::Sprites, 300),
        (AssetTab::Materials, 200),
        (AssetTab::Prefabs, 100),
    ] {
        h.state_mut().assets_tab = tab;
        let made = settle(&mut h);
        assert!((7..=21).contains(&made), "{tab:?}: {made} of {all}");
    }
    drop(h);
    leave();
}

/// The Inspector's picture of an asset is made for one whose card was never
/// in view.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_inspector_has_the_picture_of_a_card_never_in_view() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    settle(&mut h);
    assert_eq!(model_picture(&h, FAR_MODEL), None);
    let select = Cmd::SelectAsset(AssetSel::Model(FAR_MODEL.into()));
    h.state_mut().cmds.push(select);
    h.run_steps(2);
    settle(&mut h);
    assert!(model_picture(&h, FAR_MODEL).is_some());
    // The card was not asked for.
    assert!(seen(&h, FAR).is_none());

    let sprite = large_project::sprite(299);
    assert!(h.state().project.sprites[&sprite].thumb.is_none());
    h.state_mut()
        .cmds
        .push(Cmd::SelectAsset(AssetSel::Sprite(sprite.clone())));
    h.run_steps(2);
    settle(&mut h);
    assert!(h.state().project.sprites[&sprite].thumb.is_some());
    drop(h);
    leave();
}

/// A picture is made again when the asset's file changes, once it is shown.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_picture_is_made_again_when_the_file_changes() {
    let Some((mut h, dir)) = project(SIZES) else {
        return;
    };
    scroll_to(&mut h, FAR);
    settle(&mut h);
    let before = model_picture(&h, FAR_MODEL).expect("its picture");
    wheel(&mut h, -100_000.0);
    settle(&mut h);

    // (Model 577 has the shape 1, as one in four.)
    let shape = dir.path().join("assets/shared/models/shape-1.prim.ron");
    let text = std::fs::read_to_string(&shape).unwrap();
    std::fs::write(&shape, text.replace("radius: 0.6", "radius: 0.9")).unwrap();
    let from = std::time::Instant::now();
    while model_picture(&h, FAR_MODEL).is_some() {
        assert!(from.elapsed().as_secs() < 180, "no rebake");
        std::thread::sleep(std::time::Duration::from_millis(100));
        h.step();
    }
    settle(&mut h);
    assert_eq!(model_picture(&h, FAR_MODEL), None, "not in view");
    scroll_to(&mut h, FAR);
    settle(&mut h);
    let after = model_picture(&h, FAR_MODEL).expect("made again");
    assert_ne!(after, before);

    // A material's, which the editor holds: the next frame that shows it.
    h.state_mut().assets_tab = AssetTab::Materials;
    wheel(&mut h, -100_000.0);
    settle(&mut h);
    let name = "materials/set-00/paint-0000";
    let id = |h: &Harness<'static, App>| h.state().material_thumbs[name].1.id();
    let before = id(&h);
    h.state_mut().lib.materials.get_mut(name).unwrap().tint = [1, 2, 3, 255];
    settle(&mut h);
    assert_ne!(id(&h), before);
    drop(h);
    leave();
}

/// A prefab's picture is made again once the prefab is saved.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_prefab_picture_is_made_again_when_the_prefab_is_saved() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    h.state_mut().assets_tab = AssetTab::Prefabs;
    settle(&mut h);
    let name = "prefabs/set-00/thing-0000";
    let id = |h: &Harness<'static, App>| h.state().prefab_thumbs[name].1.id();
    let before = id(&h);
    h.state_mut().cmds.push(Cmd::EditPrefab(name.into()));
    h.run_steps(3);
    let root = h.state_mut().doc.scene.get_mut(&[0]).unwrap();
    root.model.as_mut().unwrap().path = large_project::model(1);
    h.run_steps(3);
    h.state_mut().cmds.push(Cmd::ExitPrefab);
    h.run_steps(3);
    settle(&mut h);
    assert_ne!(id(&h), before);
    drop(h);
    leave();
}

/// A color dragged in a material changes the library every frame, and the
/// list of a tab that shows none of it is not made again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_color_dragged_in_a_material_keeps_the_list_of_the_models() {
    let Some((mut h, _dir)) = project(SIZES) else {
        return;
    };
    h.state_mut().assets_tab = AssetTab::Models;
    settle(&mut h);
    let name = "materials/set-00/paint-0000";
    let was = h.state().lib.rev();
    for step in 1..=4 {
        // (What the Inspector does while the color is dragged.)
        let app = h.state_mut();
        app.lib.materials.get_mut(name).unwrap().tint[0] = step * 40;
        app.cmds.push(Cmd::SaveMaterial(name.into()));
        h.step();
        assert_eq!(h.state().tally.listed, 0, "step {step}");
    }
    assert_ne!(h.state().lib.rev(), was, "the library did change");
    drop(h);
    leave();
}

/// The graphics card holds the meshes the views draw, not the project's.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn meshes_go_to_the_graphics_card_when_a_view_draws_them() {
    let mut held = Vec::new();
    for models in [300, 1200] {
        let Some((mut h, _dir)) = project(Sizes {
            models,
            sprites: 8,
            materials: 4,
            prefabs: 2,
        }) else {
            return;
        };
        let before = h.state().scene_view.mesh_memory();
        assert!(before > 0, "the scene's four models are drawn");
        held.push(before);
        // Another model in the scene is another mesh on the card.
        let add = Cmd::AddAsset(
            crate::viewport::AssetPayload::Model(large_project::model(100)),
            None,
        );
        h.state_mut().cmds.push(add);
        h.run_steps(4);
        assert!(h.state().scene_view.mesh_memory() > before);
        drop(h);
        leave();
    }
    assert_eq!(held[0], held[1], "whatever the project has");
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_project_of_many_groups_still_shows_cards() {
    let dir = large_project::temp_dir();
    large_project::generate(dir.path(), SIZES);
    let manifest = dir.path().join("assets/manifest.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    for i in 0..60 {
        text.push_str(&format!("\n[groups.a-group-with-a-long-name-{i:02}]\n"));
    }
    std::fs::write(&manifest, text).unwrap();
    let Some(mut h) = large_project::open(dir.path(), Some("scenes/main.scene.ron")) else {
        return;
    };
    h.run_steps(4);
    assert!(h.state().groups.names.len() > 60);
    let grid = grid(&h);
    assert!(grid.height() > 80.0, "the grid has no room: {grid:?}");
    settle(&mut h);
    assert!(models_with_pictures(&h) > 0, "no card was in view");
    leave();
}

/// Assets › Surface palette (issue #367): the file's surfaces, their baked
/// pictures and the ball that shows them all.
#[test]
#[ignore = "GPU; run with --ignored --test-threads=1"]
fn a_surface_palette_is_shown_with_its_surfaces_and_ball() {
    let setup = |_: &std::path::Path, project: &std::path::Path| {
        let assets = project.join("assets");
        let mut manifest = std::fs::read_to_string(assets.join("manifest.toml")).unwrap();
        for (name, color) in [
            ("test_plaster", [200u8, 180, 160]),
            ("test_brick", [160, 60, 40]),
        ] {
            let file = std::fs::File::create(assets.join(format!("shared/sprites/{name}.png")));
            let mut png = png::Encoder::new(file.unwrap(), 16, 16);
            png.set_color(png::ColorType::Rgb);
            let rgb = color.repeat(16 * 16);
            png.write_header().unwrap().write_image_data(&rgb).unwrap();
            manifest += &format!(
                "\n[sprites.{name}]\nfile = \"sprites/{name}.png\"\npalette_only = true\n"
            );
        }
        manifest += "\n[palettes.town]\nfile = \"surfaces/town.palette.ron\"\n";
        std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
        std::fs::create_dir_all(assets.join("surfaces")).unwrap();
        std::fs::write(
            assets.join("surfaces/town.palette.ron"),
            r##"(version: 1, entries: [
                (index: 0, name: "plaster", color: "sprites/test_plaster", tint: "walls"),
                (index: 3, name: "brick", color: "sprites/test_brick", untile: true),
            ], tints: [(name: "walls", color: "#e8d9b0")])"##,
        )
        .unwrap();
    };
    let Some((mut h, _tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 940.0), setup) else {
        return;
    };
    let logical = "surfaces/town".to_string();
    h.state_mut()
        .cmds
        .push(Cmd::SelectAsset(AssetSel::Palette(logical.clone())));
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Inspector));
    h.run_steps(4);
    for text in ["0  plaster", "3  brick", "walls, ", "untiled"] {
        assert!(
            h.query_all_by_label_contains(text.trim_end_matches(", "))
                .next()
                .is_some(),
            "the inspector says `{text}`"
        );
    }
    let made = &h.state().palette_pictures;
    for which in [None, Some(0), Some(3)] {
        assert!(
            made.contains_key(&(logical.clone(), which)),
            "picture {which:?}"
        );
    }
    evidence(&mut h, "palette_inspector.png");
    // Edited outside, as an agent would: the open editor follows.
    let file = std::path::Path::new("assets/surfaces/town.palette.ron");
    let text = std::fs::read_to_string(file).unwrap();
    std::fs::write(file, text.replace("#e8d9b0", "#2040c0")).unwrap();
    let start = std::time::Instant::now();
    while h.state().lib.surface_palettes[&logical].tints[0].color != "#2040c0" {
        assert!(
            start.elapsed().as_secs() < 30,
            "the edit never reached the editor"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
        h.run_steps(2);
    }
    leave_temp_project(&repo);
}
